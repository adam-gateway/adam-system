//! The thumbs on the answers of a thread (`rateAnswer`, `listAnswerRatings`), and their counts by model for the
//! service of the staff console.
//!
//! A rating is the owner's own, one per answer: the last press counts, and none takes it off. It keeps the model
//! that wrote the answer, which the thread's log says and the client is not asked for, and **no text**.

use jiff::SignedDuration;
use orch_core::{EventBody, EventKind, ThreadId, ThreadRecord};
use orch_ports::{
    AnswerRating, AnswerRatingCount, AnswerRatingStore as _, AnswerThumb, Clock as _,
    MAX_RATED_MODEL_CHARS, Ports, ThreadStore as _,
};

use super::App;
use crate::{AppError, Requester};

/// How many events one read of a kind takes.
const PAGE: u32 = 500;

impl<P: Ports> App<P> {
    /// Rates the answer `message_id` of the person's own thread, or takes its rating off (`None`). Needs
    /// `thread.write`.
    ///
    /// # Errors
    /// [`AppError::NotFound`] for a thread that is not theirs and for a message that is no answer of it;
    /// [`AppError::Forbidden`] without the permission; [`AppError::Store`] when the store fails.
    pub async fn rate_answer(
        &self,
        who: &impl Requester,
        thread: ThreadId,
        message_id: &str,
        thumb: Option<AnswerThumb>,
    ) -> Result<(), AppError> {
        let record = self.owned_for_writing(who, thread).await?;
        let store = self.ports().store();
        let Some(thumb) = thumb else {
            store.unrate_answer(record.id, message_id).await?;
            return Ok(());
        };
        let seq = self
            .answer_seq(&record, message_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let model = self.model_of_answer(&record, seq).await?;
        store
            .rate_answer(&AnswerRating {
                thread_id: record.id,
                message_id: message_id.to_owned(),
                thumb,
                model: model
                    .filter(|m| !m.is_empty() && m.chars().count() <= MAX_RATED_MODEL_CHARS),
                at: self.ports().clock().now(),
            })
            .await?;
        Ok(())
    }

    /// The rated answers of the person's own thread. Needs `thread.read`.
    ///
    /// # Errors
    /// [`AppError::NotFound`], [`AppError::Forbidden`], [`AppError::Store`].
    pub async fn answer_ratings(
        &self,
        who: &impl Requester,
        thread: ThreadId,
    ) -> Result<Vec<AnswerRating>, AppError> {
        let record = self.owned_for_reading(who, thread).await?;
        Ok(self.ports().store().answer_ratings(record.id).await?)
    }

    /// Everybody's ratings of the last `days`, counted by model. **It asks for no permission**: only the internal
    /// listener's report reader reaches it.
    ///
    /// # Errors
    /// [`AppError::Store`] when the store fails.
    pub async fn answer_rating_counts_for_service(
        &self,
        days: u32,
    ) -> Result<Vec<AnswerRatingCount>, AppError> {
        let since = self
            .ports()
            .clock()
            .now()
            .checked_sub(SignedDuration::from_hours(24 * i64::from(days)))
            .map_err(|_| AppError::Invalid("the clock is out of range".to_owned()))?;
        Ok(self.ports().store().answer_rating_counts(since).await?)
    }

    /// Where the thread's log first holds the answer the stream calls `id`.
    async fn answer_seq(&self, record: &ThreadRecord, id: &str) -> Result<Option<i64>, AppError> {
        let store = self.ports().store();
        let mut after = 0;
        loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::AgentMessage, after, PAGE)
                .await?;
            for event in &page {
                if let EventBody::AgentMessage(said) = &event.body {
                    // the stream says a message that repeats an id as `<id>~<seq>`
                    if id == said.message_id || id == format!("{}~{}", said.message_id, event.seq) {
                        return Ok(Some(event.seq));
                    }
                }
            }
            match page.last() {
                Some(last) if page.len() == PAGE as usize => after = last.seq,
                _ => return Ok(None),
            }
        }
    }

    /// The model of the turn that holds the event `seq`: the last call of the agent's own between the person's
    /// message before it and the one after. `None` when the agent did not say.
    async fn model_of_answer(
        &self,
        record: &ThreadRecord,
        seq: i64,
    ) -> Result<Option<String>, AppError> {
        let store = self.ports().store();
        let (mut from, mut until) = (0, i64::MAX);
        'turn: loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::UserMessage, from, PAGE)
                .await?;
            for event in &page {
                if event.seq > seq {
                    until = event.seq;
                    break 'turn;
                }
                from = event.seq;
            }
            if page.len() < PAGE as usize {
                break;
            }
        }
        let mut model = None;
        loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::ModelUsage, from, PAGE)
                .await?;
            for event in &page {
                if event.seq > until {
                    return Ok(model);
                }
                if let EventBody::ModelUsage(call) = &event.body
                    && call.path.is_empty()
                {
                    model = Some(call.model.clone());
                }
                from = event.seq;
            }
            if page.len() < PAGE as usize {
                return Ok(model);
            }
        }
    }
}
