//! A person's thumb up or down on an answer of a thread, and the port that keeps it.
//!
//! A rating holds the thumb, the id of the message and the model that wrote it, and **no text**: what the
//! answer said stays in the thread's log. The rows belong to the thread: erasing it erases them (a foreign
//! key with `ON DELETE CASCADE` in the SQL stores, the thread's entry in the memory store).
//!
//! The store trusts its caller on who and what: the application checked that the thread is the person's
//! and that the message is an answer of it.

use std::future::Future;

use jiff::Timestamp;
use orch_core::ThreadId;

use crate::StoreError;

/// The most characters of a model's name that a rating keeps.
pub const MAX_RATED_MODEL_CHARS: usize = 200;

/// What the person thought of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnswerThumb {
    /// It was good.
    Up,
    /// It was not.
    Down,
}

impl AnswerThumb {
    /// The wire spelling and column value.
    pub const fn as_str(self) -> &'static str {
        match self {
            AnswerThumb::Up => "up",
            AnswerThumb::Down => "down",
        }
    }

    /// The thumb a stored or sent word names.
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "up" => Some(AnswerThumb::Up),
            "down" => Some(AnswerThumb::Down),
            _ => None,
        }
    }
}

/// The rating of one answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerRating {
    /// The thread.
    pub thread_id: ThreadId,
    /// The answer, by the stream's id.
    pub message_id: String,
    /// The thumb.
    pub thumb: AnswerThumb,
    /// The model that wrote the answer, when the log says.
    pub model: Option<String>,
    /// When it was rated last.
    pub at: Timestamp,
}

/// How many answers of one model have each thumb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerRatingCount {
    /// The model; `None` counts the answers whose model the log does not say.
    pub model: Option<String>,
    /// The answers with a thumb up.
    pub up: u64,
    /// The answers with a thumb down.
    pub down: u64,
}

/// The ratings of the answers of a thread.
///
/// Every [`ThreadStore`](crate::ThreadStore) is one: a rating belongs to a thread. The conformance suite is
/// [`answer_rating_store_conformance!`](crate::answer_rating_store_conformance).
pub trait AnswerRatingStore {
    /// Keeps a rating, in place of the one the answer had.
    ///
    /// # Errors
    /// [`StoreError::NotFound`] for a thread that is not there.
    fn rate_answer(
        &self,
        rating: &AnswerRating,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Takes the rating of an answer off; whether there was one.
    fn unrate_answer(
        &self,
        thread: ThreadId,
        message_id: &str,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;

    /// The ratings of a thread, in the order of their message ids.
    fn answer_ratings(
        &self,
        thread: ThreadId,
    ) -> impl Future<Output = Result<Vec<AnswerRating>, StoreError>> + Send;

    /// The ratings of every thread made at or after `since`, counted by model: the most rated model first,
    /// then by name, the unknown model before the named ones of its count. It names no person, thread or message.
    fn answer_rating_counts(
        &self,
        since: Timestamp,
    ) -> impl Future<Output = Result<Vec<AnswerRatingCount>, StoreError>> + Send;
}
