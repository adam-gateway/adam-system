//! `AnswerRatingStore` over Postgres: the thumbs on the answers of a thread (table `answer_ratings`). The SQLite
//! adapter's twin ([`store-sqlite/src/answer_ratings.rs`](../../store-sqlite/src/answer_ratings.rs)).

use jiff::Timestamp;
use orch_core::ThreadId;
use orch_ports::{
    AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerReportCursor, AnswerThumb,
    RatedAnswerSummary, RatedTexts, StoreError,
};
use uuid::Uuid;

use tokio_postgres::Row as PgRow;

use crate::codec::{get, get_ts, to_db};
use crate::error::store_err;
use crate::sql::query;
use crate::store::PgStore;

fn thumb_of(word: &str) -> Result<AnswerThumb, StoreError> {
    AnswerThumb::parse(word).ok_or_else(|| StoreError::corrupt("a stored thumb is unknown"))
}

fn summary_of(row: &PgRow) -> Result<RatedAnswerSummary, StoreError> {
    Ok(RatedAnswerSummary {
        id: get(row, "id")?,
        thumb: thumb_of(&get::<String>(row, "thumb")?)?,
        model: get(row, "model")?,
        at: get_ts(row, "rated_at")?,
        delete_after: get_ts(row, "delete_after")?,
    })
}

impl AnswerRatingStore for PgStore {
    async fn rate_answer(
        &self,
        rating: &AnswerRating,
        texts: Option<&RatedTexts>,
    ) -> Result<(), StoreError> {
        // the thread's row is read in the statement, so a thread that is not there writes nothing; one that is
        // erased meanwhile is the foreign key's to refuse
        let done = query(
            "INSERT INTO answer_ratings (thread_id, message_id, thumb, model, rated_at, \
                                         id, question_text, answer_text, delete_after) \
             SELECT id, $2, $3, $4, $5, $6, $7, $8, $9 FROM threads WHERE id = $1 \
             ON CONFLICT (thread_id, message_id) DO UPDATE \
             SET thumb = EXCLUDED.thumb, model = EXCLUDED.model, rated_at = EXCLUDED.rated_at, \
                 id = EXCLUDED.id, question_text = EXCLUDED.question_text, \
                 answer_text = EXCLUDED.answer_text, delete_after = EXCLUDED.delete_after",
        )
        .bind(rating.thread_id.0)
        .bind(rating.message_id.as_str())
        .bind(rating.thumb.as_str())
        .bind(rating.model.as_deref())
        .bind(to_db(rating.at))
        .bind(rating.id)
        .bind(texts.and_then(|t| t.question.as_deref()))
        .bind(texts.map(|t| t.answer.as_str()))
        .bind(texts.map(|t| to_db(t.delete_after)))
        .execute(self.pool())
        .await
        .map_err(store_err)?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn unrate_answer(&self, thread: ThreadId, message_id: &str) -> Result<bool, StoreError> {
        let done = query("DELETE FROM answer_ratings WHERE thread_id = $1 AND message_id = $2")
            .bind(thread.0)
            .bind(message_id)
            .execute(self.pool())
            .await
            .map_err(store_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn answer_ratings(&self, thread: ThreadId) -> Result<Vec<AnswerRating>, StoreError> {
        query(
            "SELECT id, message_id, thumb, model, rated_at FROM answer_ratings WHERE thread_id = $1 \
             ORDER BY message_id COLLATE \"C\"",
        )
        .bind(thread.0)
        .fetch_all(self.pool())
        .await
        .map_err(store_err)?
        .iter()
        .map(|row| {
            Ok(AnswerRating {
                id: get(row, "id")?,
                thread_id: thread,
                message_id: get(row, "message_id")?,
                thumb: thumb_of(&get::<String>(row, "thumb")?)?,
                model: get(row, "model")?,
                at: get_ts(row, "rated_at")?,
            })
        })
        .collect()
    }

    async fn answer_rating_counts(
        &self,
        since: Timestamp,
    ) -> Result<Vec<AnswerRatingCount>, StoreError> {
        query(
            "SELECT model, count(*) FILTER (WHERE thumb = 'up') AS up, \
                    count(*) FILTER (WHERE thumb = 'down') AS down \
             FROM answer_ratings WHERE rated_at >= $1 GROUP BY model \
             ORDER BY count(*) DESC, model COLLATE \"C\" NULLS FIRST",
        )
        .bind(to_db(since))
        .fetch_all(self.pool())
        .await
        .map_err(store_err)?
        .iter()
        .map(|row| {
            let (up, down): (i64, i64) = (get(row, "up")?, get(row, "down")?);
            Ok(AnswerRatingCount {
                model: get(row, "model")?,
                up: u64::try_from(up).unwrap_or_default(),
                down: u64::try_from(down).unwrap_or_default(),
            })
        })
        .collect()
    }
    async fn rated_answer_summaries(
        &self,
        now: Timestamp,
        thumb: Option<AnswerThumb>,
        after: Option<AnswerReportCursor>,
        limit: u32,
    ) -> Result<Vec<RatedAnswerSummary>, StoreError> {
        // the newest first (`answer_ratings_shared_idx`); the texts are not selected
        query(
            "SELECT id, thumb, model, rated_at, delete_after FROM answer_ratings \
             WHERE answer_text IS NOT NULL AND delete_after > $1 \
               AND ($2::text IS NULL OR thumb = $2) \
               AND ($3::timestamptz IS NULL OR (rated_at, id) < ($3::timestamptz, $4::uuid)) \
             ORDER BY rated_at DESC, id DESC LIMIT $5",
        )
        .bind(to_db(now))
        .bind(thumb.map(AnswerThumb::as_str))
        .bind(after.map(|a| to_db(a.created_at)))
        .bind(after.map(|a| a.id))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await
        .map_err(store_err)?
        .iter()
        .map(summary_of)
        .collect()
    }

    async fn rated_answer(
        &self,
        now: Timestamp,
        id: Uuid,
    ) -> Result<Option<(RatedAnswerSummary, RatedTexts)>, StoreError> {
        query(
            "SELECT id, thumb, model, rated_at, delete_after, question_text, answer_text \
             FROM answer_ratings WHERE id = $1 AND answer_text IS NOT NULL AND delete_after > $2",
        )
        .bind(id)
        .bind(to_db(now))
        .fetch_optional(self.pool())
        .await
        .map_err(store_err)?
        .map(|row| {
            let summary = summary_of(&row)?;
            let texts = RatedTexts {
                question: get(&row, "question_text")?,
                answer: get(&row, "answer_text")?,
                delete_after: summary.delete_after,
            };
            Ok((summary, texts))
        })
        .transpose()
    }

    async fn forget_rated_texts(&self, now: Timestamp, limit: u32) -> Result<u32, StoreError> {
        // the oldest due first (`answer_ratings_due_idx`), locked without waiting: a row another replica's sweep
        // holds is left to it
        query(
            "WITH c AS ( \
               SELECT id FROM answer_ratings WHERE delete_after <= $1 \
               ORDER BY delete_after, id LIMIT $2 FOR UPDATE SKIP LOCKED) \
             UPDATE answer_ratings SET question_text = NULL, answer_text = NULL, delete_after = NULL \
             WHERE id IN (SELECT id FROM c)",
        )
        .bind(to_db(now))
        .bind(i64::from(limit))
        .execute(self.pool())
        .await
        .map(|r| u32::try_from(r.rows_affected()).unwrap_or(u32::MAX))
        .map_err(store_err)
    }
}
