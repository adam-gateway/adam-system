//! `AnswerRatingStore` over SQLite: the thumbs on the answers of a thread (table `answer_ratings`). The Postgres
//! adapter's twin ([`store-postgres/src/answer_ratings.rs`](../../store-postgres/src/answer_ratings.rs)).

use jiff::Timestamp;
use orch_core::ThreadId;
use orch_ports::{AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerThumb, StoreError};
use rusqlite::params;

use crate::SqliteStore;
use crate::codec::{from_db, to_db};
use crate::error::store_err;
use crate::store::{rows, write};

impl AnswerRatingStore for SqliteStore {
    async fn rate_answer(&self, rating: &AnswerRating) -> Result<(), StoreError> {
        let r = rating.clone();
        let at = to_db(r.at)?;
        self.call(move |conn| {
            write(conn, |tx| {
                let done = tx
                    .execute(
                        // `WHERE` ends the `SELECT`, so SQLite reads `ON CONFLICT` as the upsert's
                        "INSERT INTO answer_ratings (thread_id, message_id, thumb, model, rated_at) \
                         SELECT id, ?2, ?3, ?4, ?5 FROM threads WHERE id = ?1 \
                         ON CONFLICT (thread_id, message_id) DO UPDATE \
                         SET thumb = excluded.thumb, model = excluded.model, rated_at = excluded.rated_at",
                        params![
                            r.thread_id.0.to_string(),
                            r.message_id,
                            r.thumb.as_str(),
                            r.model,
                            at
                        ],
                    )
                    .map_err(store_err)?;
                if done == 0 {
                    return Err(StoreError::NotFound);
                }
                Ok(())
            })
        })
        .await
    }

    async fn unrate_answer(&self, thread: ThreadId, message_id: &str) -> Result<bool, StoreError> {
        let (thread, message) = (thread.0.to_string(), message_id.to_owned());
        self.call(move |conn| {
            write(conn, |tx| {
                let done = tx
                    .execute(
                        "DELETE FROM answer_ratings WHERE thread_id = ?1 AND message_id = ?2",
                        params![thread, message],
                    )
                    .map_err(store_err)?;
                Ok(done > 0)
            })
        })
        .await
    }

    async fn answer_ratings(&self, thread: ThreadId) -> Result<Vec<AnswerRating>, StoreError> {
        let id = thread.0.to_string();
        self.call(move |conn| {
            rows(
                conn,
                "SELECT message_id, thumb, model, rated_at FROM answer_ratings WHERE thread_id = ?1 \
                 ORDER BY message_id",
                &[&id],
                |row| {
                    let thumb: String = row.get(1).map_err(store_err)?;
                    Ok(AnswerRating {
                        thread_id: thread,
                        message_id: row.get(0).map_err(store_err)?,
                        thumb: AnswerThumb::parse(&thumb)
                            .ok_or_else(|| StoreError::corrupt("a stored thumb is unknown"))?,
                        model: row.get(2).map_err(store_err)?,
                        at: from_db(row.get(3).map_err(store_err)?)?,
                    })
                },
            )
        })
        .await
    }

    async fn answer_rating_counts(
        &self,
        since: Timestamp,
    ) -> Result<Vec<AnswerRatingCount>, StoreError> {
        let since = to_db(since)?;
        self.call(move |conn| {
            rows(
                conn,
                "SELECT model, sum(thumb = 'up'), sum(thumb = 'down') FROM answer_ratings \
                 WHERE rated_at >= ?1 GROUP BY model ORDER BY count(*) DESC, model",
                &[&since],
                |row| {
                    let (up, down): (i64, i64) = (
                        row.get(1).map_err(store_err)?,
                        row.get(2).map_err(store_err)?,
                    );
                    Ok(AnswerRatingCount {
                        model: row.get(0).map_err(store_err)?,
                        up: u64::try_from(up).unwrap_or_default(),
                        down: u64::try_from(down).unwrap_or_default(),
                    })
                },
            )
        })
        .await
    }
}
