//! The in-memory ratings of answers: the reference implementation of the conformance suite
//! (`answer_rating_store_conformance!`). The rows live in the thread's entry, so erasing a thread erases
//! them, as the foreign key of the SQL stores does.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::Timestamp;
use orch_core::ThreadId;
use uuid::Uuid;

use super::MemoryStore;
use crate::{
    AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerReportCursor, AnswerThumb,
    RatedAnswerSummary, RatedTexts, StoreError,
};

/// What a thread's entry keeps of ratings, by message id.
pub(super) type Rows = BTreeMap<String, Row>;

/// One rating, and the texts shared with it.
#[derive(Clone)]
pub(super) struct Row {
    rating: AnswerRating,
    texts: Option<RatedTexts>,
}

impl Row {
    /// The rating and its texts, while they are kept.
    fn shared(&self, now: Timestamp) -> Option<(RatedAnswerSummary, RatedTexts)> {
        let texts = self.texts.clone().filter(|t| t.delete_after > now)?;
        let summary = RatedAnswerSummary {
            id: self.rating.id,
            thumb: self.rating.thumb,
            model: self.rating.model.clone(),
            at: self.rating.at,
            delete_after: texts.delete_after,
        };
        Some((summary, texts))
    }
}

impl AnswerRatingStore for MemoryStore {
    async fn rate_answer(
        &self,
        rating: &AnswerRating,
        texts: Option<&RatedTexts>,
    ) -> Result<(), StoreError> {
        self.with_ratings(rating.thread_id, |rows| {
            let rows = rows.ok_or(StoreError::NotFound)?;
            let row = Row {
                rating: rating.clone(),
                texts: texts.cloned(),
            };
            rows.insert(rating.message_id.clone(), row);
            Ok(())
        })
    }

    async fn unrate_answer(&self, thread: ThreadId, message_id: &str) -> Result<bool, StoreError> {
        Ok(self.with_ratings(thread, |rows| {
            rows.is_some_and(|rows| rows.remove(message_id).is_some())
        }))
    }

    async fn answer_ratings(&self, thread: ThreadId) -> Result<Vec<AnswerRating>, StoreError> {
        Ok(self.with_ratings(thread, |rows| {
            rows.map_or_else(Vec::new, |rows| {
                rows.values().map(|row| row.rating.clone()).collect()
            })
        }))
    }

    async fn answer_rating_counts(
        &self,
        since: Timestamp,
    ) -> Result<Vec<AnswerRatingCount>, StoreError> {
        let mut by_model: BTreeMap<Option<String>, (u64, u64)> = BTreeMap::new();
        self.each_rating(|row| {
            let rating = &row.rating;
            if rating.at >= since {
                let (up, down) = by_model.entry(rating.model.clone()).or_default();
                match rating.thumb {
                    AnswerThumb::Up => *up += 1,
                    AnswerThumb::Down => *down += 1,
                }
            }
        });
        let mut counts: Vec<AnswerRatingCount> = by_model
            .into_iter()
            .map(|(model, (up, down))| AnswerRatingCount { model, up, down })
            .collect();
        // stable: models of one count stay in the order of their names
        counts.sort_by_key(|c| Reverse(c.up + c.down));
        Ok(counts)
    }

    async fn rated_answer_summaries(
        &self,
        now: Timestamp,
        thumb: Option<AnswerThumb>,
        after: Option<AnswerReportCursor>,
        limit: u32,
    ) -> Result<Vec<RatedAnswerSummary>, StoreError> {
        let mut found = Vec::new();
        self.each_rating(|row| found.extend(row.shared(now).map(|(summary, _)| summary)));
        found.retain(|s| {
            thumb.is_none_or(|t| t == s.thumb)
                && after.is_none_or(|a| (s.at, s.id) < (a.created_at, a.id))
        });
        found.sort_by_key(|s| Reverse((s.at, s.id)));
        found.truncate(limit as usize);
        Ok(found)
    }

    async fn rated_answer(
        &self,
        now: Timestamp,
        id: Uuid,
    ) -> Result<Option<(RatedAnswerSummary, RatedTexts)>, StoreError> {
        let mut found = None;
        self.each_rating(|row| {
            if row.rating.id == id {
                found = row.shared(now);
            }
        });
        Ok(found)
    }

    async fn forget_rated_texts(&self, now: Timestamp, limit: u32) -> Result<u32, StoreError> {
        let mut due = Vec::new();
        self.each_rating(|row| {
            if let Some(texts) = row.texts.as_ref().filter(|t| t.delete_after <= now) {
                due.push((
                    texts.delete_after,
                    row.rating.id,
                    row.rating.thread_id,
                    row.rating.message_id.clone(),
                ));
            }
        });
        due.sort();
        due.truncate(limit as usize);
        for (_, _, thread, message) in &due {
            self.with_ratings(*thread, |rows| {
                if let Some(row) = rows.and_then(|rows| rows.get_mut(message)) {
                    row.texts = None;
                }
            });
        }
        Ok(u32::try_from(due.len()).unwrap_or(u32::MAX))
    }
}
