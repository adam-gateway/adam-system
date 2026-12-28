//! The thumbs on the answers of a thread (`rateAnswer`, `listAnswerRatings`), and their counts by model for the
//! service of the staff console.
//!
//! A rating is the owner's own, one per answer: the last press counts, and none takes it off. It keeps the model
//! that wrote the answer, which the thread's log says and the client is not asked for.
//!
//! When the client says that the person shares the texts, it also keeps the question and the answer, **read from the
//! thread's log**, for [`RATED_TEXT_KEEP_DAYS`] days. The question is the person's own message before the answer: one
//! that somebody else wrote in the thread is left out.

use jiff::SignedDuration;
use orch_core::{Actor, Event, EventBody, EventKind, ThreadId, ThreadRecord};
use orch_ports::{
    AnswerRating, AnswerRatingCount, AnswerRatingStore as _, AnswerReportCursor, AnswerThumb,
    Clock as _, IdGen as _, MAX_RATED_MODEL_CHARS, MAX_REPORT_TEXT_BYTES, Ports,
    RATED_TEXT_KEEP_DAYS, RatedAnswerSummary, RatedTexts, ThreadStore as _,
};

use super::App;
use crate::{AppError, Requester};

/// How many events one read of a kind takes.
const PAGE: u32 = 500;

/// A text as a rating keeps it: none for blanks only, and at most [`MAX_REPORT_TEXT_BYTES`] of a longer one.
fn kept(text: &str) -> Option<String> {
    let text = text.trim();
    let end = text.floor_char_boundary(MAX_REPORT_TEXT_BYTES);
    (end > 0).then(|| text[..end].to_owned())
}

/// The turn an answer is in.
struct Turn {
    /// The position of the person's message that began it; 0 when the thread began with the agent.
    from: i64,
    /// The position of the message after it.
    until: i64,
    /// That first message, when the rater wrote it and it has words.
    question: Option<String>,
}

impl<P: Ports> App<P> {
    /// Rates the answer `message_id` of the person's own thread, or takes its rating off (`None`). With `share_texts`
    /// the question and the answer are kept beside it. Needs `thread.write`.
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
        share_texts: bool,
    ) -> Result<(), AppError> {
        let record = self.owned_for_writing(who, thread).await?;
        let store = self.ports().store();
        let Some(thumb) = thumb else {
            store.unrate_answer(record.id, message_id).await?;
            return Ok(());
        };
        let (seq, answer) = self
            .answer(&record, message_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let turn = self.turn_of(&record, &Actor::user(who.user()), seq).await?;
        let model = self.model_of(&record, &turn).await?;
        let now = self.ports().clock().now();
        let texts = if share_texts {
            let delete_after = now
                .checked_add(SignedDuration::from_hours(24 * RATED_TEXT_KEEP_DAYS))
                .map_err(|_| AppError::Invalid("the clock is out of range".to_owned()))?;
            kept(&answer).map(|answer| RatedTexts {
                question: turn.question,
                answer,
                delete_after,
            })
        } else {
            None
        };
        let rating = AnswerRating {
            id: self.ports().ids().new_id(),
            thread_id: record.id,
            message_id: message_id.to_owned(),
            thumb,
            model: model.filter(|m| !m.is_empty() && m.chars().count() <= MAX_RATED_MODEL_CHARS),
            at: now,
        };
        store.rate_answer(&rating, texts.as_ref()).await?;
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

    /// A page of everybody's rated answers whose texts are kept, newest first. It holds no text of a person and names
    /// nobody. **It asks for no permission**: only the internal listener's report reader reaches it.
    ///
    /// # Errors
    /// [`AppError::Store`] when the store fails.
    pub async fn rated_answers_for_service(
        &self,
        thumb: Option<AnswerThumb>,
        after: Option<AnswerReportCursor>,
        limit: u32,
    ) -> Result<Vec<RatedAnswerSummary>, AppError> {
        let now = self.ports().clock().now();
        let store = self.ports().store();
        Ok(store
            .rated_answer_summaries(now, thumb, after, limit)
            .await?)
    }

    /// One rated answer with its texts. **It asks for no permission**: only the internal listener's report reader
    /// reaches it, and that service records who on its staff reads.
    ///
    /// # Errors
    /// [`AppError::NotFound`] for an id nobody has, a rating with no texts, and texts past their days;
    /// [`AppError::Store`] when the store fails.
    pub async fn rated_answer_for_service(
        &self,
        id: uuid::Uuid,
    ) -> Result<(RatedAnswerSummary, RatedTexts), AppError> {
        let now = self.ports().clock().now();
        self.ports()
            .store()
            .rated_answer(now, id)
            .await?
            .ok_or(AppError::NotFound)
    }

    /// Where the thread's log first holds the answer the stream calls `id`, and its words.
    async fn answer(
        &self,
        record: &ThreadRecord,
        id: &str,
    ) -> Result<Option<(i64, String)>, AppError> {
        let store = self.ports().store();
        let mut after = 0;
        // the beginning of the answer, while the log says it in pieces: the next one of its id replaces it
        let mut partial: Option<(i64, String)> = None;
        loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::AgentMessage, after, PAGE)
                .await?;
            for Event { seq, body, .. } in &page {
                let EventBody::AgentMessage(said) = body else {
                    continue;
                };
                // the stream says a message that repeats an id as `<id>~<seq>`
                if id != said.message_id && id != format!("{}~{seq}", said.message_id) {
                    continue;
                }
                let first = partial.map_or(*seq, |(first, _)| first);
                if said.is_final {
                    return Ok(Some((first, said.text.clone())));
                }
                partial = Some((first, said.text.clone()));
            }
            match page.last() {
                Some(last) if page.len() == PAGE as usize => after = last.seq,
                _ => return Ok(partial),
            }
        }
    }

    /// The turn that holds the event `seq`: between the message before it and the one after.
    async fn turn_of(
        &self,
        record: &ThreadRecord,
        rater: &Actor,
        seq: i64,
    ) -> Result<Turn, AppError> {
        let store = self.ports().store();
        let mut turn = Turn {
            from: 0,
            until: i64::MAX,
            question: None,
        };
        loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::UserMessage, turn.from, PAGE)
                .await?;
            for event in &page {
                if event.seq > seq {
                    turn.until = event.seq;
                    return Ok(turn);
                }
                turn.from = event.seq;
                turn.question = match &event.body {
                    EventBody::UserMessage(asked) if event.actor == *rater => kept(&asked.text),
                    _ => None,
                };
            }
            if page.len() < PAGE as usize {
                return Ok(turn);
            }
        }
    }

    /// The model of a turn: the one of the last call of the agent's own. `None` when the agent did not say.
    async fn model_of(
        &self,
        record: &ThreadRecord,
        turn: &Turn,
    ) -> Result<Option<String>, AppError> {
        let store = self.ports().store();
        let mut from = turn.from;
        let mut model = None;
        loop {
            let page = store
                .list_events_of_kind(record.id, EventKind::ModelUsage, from, PAGE)
                .await?;
            for event in &page {
                if event.seq > turn.until {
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
