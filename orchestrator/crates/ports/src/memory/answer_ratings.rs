//! The in-memory ratings of answers: the reference implementation of the conformance suite
//! (`answer_rating_store_conformance!`). The rows live in the thread's entry, so erasing a thread erases
//! them, as the foreign key of the SQL stores does.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::Timestamp;
use orch_core::ThreadId;

use super::MemoryStore;
use crate::{AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerThumb, StoreError};

/// What a thread's entry keeps of ratings, by message id.
pub(super) type Rows = BTreeMap<String, AnswerRating>;

impl AnswerRatingStore for MemoryStore {
    async fn rate_answer(&self, rating: &AnswerRating) -> Result<(), StoreError> {
        self.with_ratings(rating.thread_id, |rows| {
            let rows = rows.ok_or(StoreError::NotFound)?;
            rows.insert(rating.message_id.clone(), rating.clone());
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
            rows.map_or_else(Vec::new, |rows| rows.values().cloned().collect())
        }))
    }

    async fn answer_rating_counts(
        &self,
        since: Timestamp,
    ) -> Result<Vec<AnswerRatingCount>, StoreError> {
        let mut by_model: BTreeMap<Option<String>, (u64, u64)> = BTreeMap::new();
        self.each_rating(|rating| {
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
}
