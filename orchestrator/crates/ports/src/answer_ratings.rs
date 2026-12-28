//! A person's thumb up or down on an answer of a thread, and the port that keeps it.
//!
//! A rating holds the thumb, the id of the message and the model that wrote it. When the person's client says that
//! they share them, it also holds the question and the answer ([`RatedTexts`]), for [`RATED_TEXT_KEEP_DAYS`] days:
//! then the texts go and the thumb stays. The rows belong to the thread: erasing it erases them (a foreign
//! key with `ON DELETE CASCADE` in the SQL stores, the thread's entry in the memory store).
//!
//! The store trusts its caller on who and what: the application checked that the thread is the person's
//! and that the message is an answer of it.

use std::fmt;
use std::future::Future;

use jiff::Timestamp;
use orch_core::ThreadId;
use uuid::Uuid;

use crate::{ANSWER_REPORT_KEEP_DAYS, AnswerReportCursor, StoreError};

/// The most characters of a model's name that a rating keeps.
pub const MAX_RATED_MODEL_CHARS: usize = 200;
/// How long the texts of a rating are kept: as long as a report's.
pub const RATED_TEXT_KEEP_DAYS: i64 = ANSWER_REPORT_KEEP_DAYS;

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
    /// The id of this press: another press on the answer has another one.
    pub id: Uuid,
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

/// The texts a person shares with their thumb.
#[derive(Clone, PartialEq, Eq)]
pub struct RatedTexts {
    /// Their message before the answer; `None` when it has no words, or is somebody else's.
    pub question: Option<String>,
    /// The answer.
    pub answer: String,
    /// When both are deleted.
    pub delete_after: Timestamp,
}

impl fmt::Debug for RatedTexts {
    // the texts are the person's: they appear in no log line
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RatedTexts")
            .field("delete_after", &self.delete_after)
            .finish_non_exhaustive()
    }
}

/// A rated answer whose texts are kept, as a list says it: **nothing a person wrote**, and not who or where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatedAnswerSummary {
    /// The id of the press.
    pub id: Uuid,
    /// The thumb.
    pub thumb: AnswerThumb,
    /// The model that wrote the answer, when the log says.
    pub model: Option<String>,
    /// When it was rated.
    pub at: Timestamp,
    /// When its texts are deleted.
    pub delete_after: Timestamp,
}

impl From<&RatedAnswerSummary> for AnswerReportCursor {
    fn from(last: &RatedAnswerSummary) -> Self {
        AnswerReportCursor {
            created_at: last.at,
            id: last.id,
        }
    }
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
    /// Keeps a rating and the texts shared with it, in place of what the answer had: no `texts` deletes those of the
    /// press before.
    ///
    /// # Errors
    /// [`StoreError::NotFound`] for a thread that is not there.
    fn rate_answer(
        &self,
        rating: &AnswerRating,
        texts: Option<&RatedTexts>,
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

    /// The ratings of every thread whose texts are kept at `now`, the newest first, at most `limit`, starting after
    /// `after`; those with `thumb` only, when it is named.
    fn rated_answer_summaries(
        &self,
        now: Timestamp,
        thumb: Option<AnswerThumb>,
        after: Option<AnswerReportCursor>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<RatedAnswerSummary>, StoreError>> + Send;

    /// One rating with its texts; `None` for an id nobody has and for texts that are due.
    fn rated_answer(
        &self,
        now: Timestamp,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<(RatedAnswerSummary, RatedTexts)>, StoreError>> + Send;

    /// Deletes the texts that are due at `now`, of at most `limit` ratings, the oldest first; how many. The thumbs
    /// stay.
    fn forget_rated_texts(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> impl Future<Output = Result<u32, StoreError>> + Send;
}
