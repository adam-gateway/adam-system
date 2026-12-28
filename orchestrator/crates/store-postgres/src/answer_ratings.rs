//! `AnswerRatingStore` over Postgres: the thumbs on the answers of a thread (table `answer_ratings`). The SQLite
//! adapter's twin ([`store-sqlite/src/answer_ratings.rs`](../../store-sqlite/src/answer_ratings.rs)).

use jiff::Timestamp;
use orch_core::ThreadId;
use orch_ports::{AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerThumb, StoreError};

use crate::codec::{get, get_ts, to_db};
use crate::error::store_err;
use crate::sql::query;
use crate::store::PgStore;

impl AnswerRatingStore for PgStore {
    async fn rate_answer(&self, rating: &AnswerRating) -> Result<(), StoreError> {
        // the thread's row is read in the statement, so a thread that is not there writes nothing; one that is
        // erased meanwhile is the foreign key's to refuse
        let done = query(
            "INSERT INTO answer_ratings (thread_id, message_id, thumb, model, rated_at) \
             SELECT id, $2, $3, $4, $5 FROM threads WHERE id = $1 \
             ON CONFLICT (thread_id, message_id) DO UPDATE \
             SET thumb = EXCLUDED.thumb, model = EXCLUDED.model, rated_at = EXCLUDED.rated_at",
        )
        .bind(rating.thread_id.0)
        .bind(rating.message_id.as_str())
        .bind(rating.thumb.as_str())
        .bind(rating.model.as_deref())
        .bind(to_db(rating.at))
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
            "SELECT message_id, thumb, model, rated_at FROM answer_ratings WHERE thread_id = $1 \
             ORDER BY message_id COLLATE \"C\"",
        )
        .bind(thread.0)
        .fetch_all(self.pool())
        .await
        .map_err(store_err)?
        .iter()
        .map(|row| {
            let thumb: String = get(row, "thumb")?;
            Ok(AnswerRating {
                thread_id: thread,
                message_id: get(row, "message_id")?,
                thumb: AnswerThumb::parse(&thumb)
                    .ok_or_else(|| StoreError::corrupt("a stored thumb is unknown"))?,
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
}
