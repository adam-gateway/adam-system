//! `AnswerRatingStore` over SQLite: the thumbs on the answers of a thread (table `answer_ratings`). The Postgres
//! adapter's twin ([`store-postgres/src/answer_ratings.rs`](../../store-postgres/src/answer_ratings.rs)).

use jiff::Timestamp;
use orch_core::ThreadId;
use orch_ports::{
    AnswerRating, AnswerRatingCount, AnswerRatingStore, AnswerReportCursor, AnswerThumb,
    RatedAnswerSummary, RatedTexts, StoreError,
};
use rusqlite::{Row, params};
use uuid::Uuid;

use crate::SqliteStore;
use crate::codec::{from_db, to_db};
use crate::error::store_err;
use crate::store::{exec, rows, write};

fn thumb_of(word: &str) -> Result<AnswerThumb, StoreError> {
    AnswerThumb::parse(word).ok_or_else(|| StoreError::corrupt("a stored thumb is unknown"))
}

fn id_of(text: &str) -> Result<Uuid, StoreError> {
    Uuid::parse_str(text).map_err(|_| StoreError::corrupt("the id of a rating does not decode"))
}

/// The columns `id, thumb, model, rated_at, delete_after`, in this order.
fn summary_of(row: &Row<'_>) -> Result<RatedAnswerSummary, StoreError> {
    Ok(RatedAnswerSummary {
        id: id_of(&row.get::<_, String>(0).map_err(store_err)?)?,
        thumb: thumb_of(&row.get::<_, String>(1).map_err(store_err)?)?,
        model: row.get(2).map_err(store_err)?,
        at: from_db(row.get(3).map_err(store_err)?)?,
        delete_after: from_db(row.get(4).map_err(store_err)?)?,
    })
}

impl AnswerRatingStore for SqliteStore {
    async fn rate_answer(
        &self,
        rating: &AnswerRating,
        texts: Option<&RatedTexts>,
    ) -> Result<(), StoreError> {
        let r = rating.clone();
        let due = texts.map(|t| to_db(t.delete_after)).transpose()?;
        let (question, answer) = texts
            .cloned()
            .map_or((None, None), |t| (t.question, Some(t.answer)));
        let at = to_db(r.at)?;
        self.call(move |conn| {
            write(conn, |tx| {
                let done = tx
                    .execute(
                        // `WHERE` ends the `SELECT`, so SQLite reads `ON CONFLICT` as the upsert's
                        "INSERT INTO answer_ratings (thread_id, message_id, thumb, model, rated_at, \
                                                     id, question_text, answer_text, delete_after) \
                         SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM threads WHERE id = ?1 \
                         ON CONFLICT (thread_id, message_id) DO UPDATE \
                         SET thumb = excluded.thumb, model = excluded.model, rated_at = excluded.rated_at, \
                             id = excluded.id, question_text = excluded.question_text, \
                             answer_text = excluded.answer_text, delete_after = excluded.delete_after",
                        params![
                            r.thread_id.0.to_string(),
                            r.message_id,
                            r.thumb.as_str(),
                            r.model,
                            at,
                            r.id.to_string(),
                            question,
                            answer,
                            due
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
                "SELECT message_id, thumb, model, rated_at, id FROM answer_ratings WHERE thread_id = ?1 \
                 ORDER BY message_id",
                &[&id],
                |row| {
                    Ok(AnswerRating {
                        id: id_of(&row.get::<_, String>(4).map_err(store_err)?)?,
                        thread_id: thread,
                        message_id: row.get(0).map_err(store_err)?,
                        thumb: thumb_of(&row.get::<_, String>(1).map_err(store_err)?)?,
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
    async fn rated_answer_summaries(
        &self,
        now: Timestamp,
        thumb: Option<AnswerThumb>,
        after: Option<AnswerReportCursor>,
        limit: u32,
    ) -> Result<Vec<RatedAnswerSummary>, StoreError> {
        let now = to_db(now)?;
        let at = after.map(|a| to_db(a.created_at)).transpose()?;
        let id = after.map(|a| a.id.to_string());
        self.call(move |conn| {
            rows(
                conn,
                "SELECT id, thumb, model, rated_at, delete_after FROM answer_ratings \
                 WHERE answer_text IS NOT NULL AND delete_after > ?1 AND (?2 IS NULL OR thumb = ?2) \
                   AND (?3 IS NULL OR (rated_at, id) < (?3, ?4)) \
                 ORDER BY rated_at DESC, id DESC LIMIT ?5",
                &[
                    &now,
                    &thumb.map(AnswerThumb::as_str),
                    &at,
                    &id,
                    &i64::from(limit),
                ],
                summary_of,
            )
        })
        .await
    }

    async fn rated_answer(
        &self,
        now: Timestamp,
        id: Uuid,
    ) -> Result<Option<(RatedAnswerSummary, RatedTexts)>, StoreError> {
        let (now, id) = (to_db(now)?, id.to_string());
        self.call(move |conn| {
            let found = rows(
                conn,
                "SELECT id, thumb, model, rated_at, delete_after, question_text, answer_text \
                 FROM answer_ratings WHERE id = ?1 AND answer_text IS NOT NULL AND delete_after > ?2",
                &[&id, &now],
                |row| {
                    let summary = summary_of(row)?;
                    let texts = RatedTexts {
                        question: row.get(5).map_err(store_err)?,
                        answer: row.get(6).map_err(store_err)?,
                        delete_after: summary.delete_after,
                    };
                    Ok((summary, texts))
                },
            )?;
            Ok(found.into_iter().next())
        })
        .await
    }

    async fn forget_rated_texts(&self, now: Timestamp, limit: u32) -> Result<u32, StoreError> {
        let now = to_db(now)?;
        self.call(move |conn| {
            exec(
                conn,
                "UPDATE answer_ratings SET question_text = NULL, answer_text = NULL, delete_after = NULL \
                 WHERE id IN (SELECT id FROM answer_ratings WHERE delete_after <= ?1 \
                              ORDER BY delete_after, id LIMIT ?2)",
                &[&now, &i64::from(limit)],
            )
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        })
        .await
    }
}
