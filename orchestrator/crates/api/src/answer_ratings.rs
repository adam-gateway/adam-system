//! The handlers behind the procedures `rateAnswer` and `listAnswerRatings` (`schema/chat/answer_ratings.cstack`), and
//! what a service reads. The procedures are the API (ADR 0133: procedures, not REST).
//!
//! | Route | Procedure | Needs | Success |
//! |---|---|---|---|
//! | `PUT /api/threads/{id}/ratings/{messageId}` | `rateAnswer` | `thread.write` | 200 the rating now |
//! | `GET /api/threads/{id}/ratings` | `listAnswerRatings` | `thread.read` | 200 the rated answers |
//!
//! A thread that is not the caller's and a message that is no answer of it are 404. Every answer is `no-store`.

use std::sync::Arc;

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use orch_app::{App, AppError};
use orch_ports::{AnswerReportCursor, AnswerThumb, Ports, Principal, RatedAnswerSummary};
use serde::{Deserialize, Serialize};

use crate::ApiState;
use crate::extract::ApiJson;
use crate::links::no_store;
use crate::problem::ApiError;
use crate::routes::parse_thread_id;

type ApiResult<T> = Result<T, ApiError>;

/// Contract `RateAnswerRequest`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Body {
    thumb: Option<String>,
    share_texts: Option<bool>,
}

/// Contract `AnswerRating`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Rated {
    message_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumb: Option<&'static str>,
}

/// `PUT /api/threads/{id}/ratings/{messageId}` (`rateAnswer`).
pub(crate) async fn rate<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
    Path((id, message_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<Body>,
) -> ApiResult<Response> {
    let thread = parse_thread_id(&id)?;
    let thumb = body
        .thumb
        .map(|word| {
            AnswerThumb::parse(&word)
                .ok_or_else(|| AppError::Unprocessable("`thumb` is one of up, down".to_owned()))
        })
        .transpose()?;
    state
        .app
        .rate_answer(
            &principal,
            thread,
            &message_id,
            thumb,
            body.share_texts.unwrap_or(false),
        )
        .await?;
    Ok(no_store(
        StatusCode::OK,
        Rated {
            message_id,
            thumb: thumb.map(AnswerThumb::as_str),
        },
    ))
}

/// `GET /api/threads/{id}/ratings` (`listAnswerRatings`).
pub(crate) async fn list<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let thread = parse_thread_id(&id)?;
    let rated: Vec<Rated> = state
        .app
        .answer_ratings(&principal, thread)
        .await?
        .into_iter()
        .map(|r| Rated {
            message_id: r.message_id,
            thumb: Some(r.thumb.as_str()),
        })
        .collect();
    Ok(no_store(StatusCode::OK, rated))
}

/// The thumbs of one model.
#[derive(Serialize)]
struct Counted {
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    up: u64,
    down: u64,
}

#[derive(Serialize)]
struct Counts {
    models: Vec<Counted>,
}

/// Counts everybody's thumbs of the last `days` by model, for the service an operator's staff use, on the internal
/// listener. **It authenticates nobody**: mount it only behind `orch_credential_broker::rating_router`, which lets
/// that one service through.
///
/// 200 `{models: [{model?, up, down}]}`, the most rated model first; 503 when the store cannot be reached.
pub async fn count_answer_ratings_for_service<P: Ports>(app: Arc<App<P>>, days: u32) -> Response {
    match app.answer_rating_counts_for_service(days).await {
        Ok(counts) => no_store(
            StatusCode::OK,
            Counts {
                models: counts
                    .into_iter()
                    .map(|c| Counted {
                        model: c.model,
                        up: c.up,
                        down: c.down,
                    })
                    .collect(),
            },
        ),
        Err(refused) => ApiError::from(refused).into_response(),
    }
}

/// A rated answer in the list a service reads. It holds nothing a person wrote.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    id: String,
    thumb: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    rated_at: String,
    delete_after: String,
}

impl From<RatedAnswerSummary> for Listed {
    fn from(found: RatedAnswerSummary) -> Self {
        Listed {
            id: found.id.to_string(),
            thumb: found.thumb.as_str(),
            model: found.model,
            rated_at: found.at.to_string(),
            delete_after: found.delete_after.to_string(),
        }
    }
}

/// A page of the list, and what to send back as `after` for the next one.
#[derive(Serialize)]
struct ListedPage {
    answers: Vec<Listed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<String>,
}

/// Lists everybody's rated answers whose texts are kept, without the texts, for the same service and behind the same
/// door as [`count_answer_ratings_for_service`]. **It authenticates nobody.**
///
/// 200 `{answers, next?}`, newest first; 503 when the store cannot be reached.
pub async fn list_rated_answers_for_service<P: Ports>(
    app: Arc<App<P>>,
    thumb: Option<AnswerThumb>,
    after: Option<AnswerReportCursor>,
    limit: u32,
) -> Response {
    // one more than asked says whether a page follows
    let mut found = match app
        .rated_answers_for_service(thumb, after, limit.saturating_add(1))
        .await
    {
        Ok(found) => found,
        Err(refused) => return ApiError::from(refused).into_response(),
    };
    let more = found.len() > limit as usize;
    found.truncate(limit as usize);
    let next = found
        .last()
        .filter(|_| more)
        .map(|last| AnswerReportCursor::from(last).to_string());
    let answers = found.into_iter().map(Listed::from).collect();
    no_store(StatusCode::OK, ListedPage { answers, next })
}

/// One rated answer as a service reads it: the texts, and not who rated it or in which thread.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Opened {
    #[serde(flatten)]
    listed: Listed,
    #[serde(skip_serializing_if = "Option::is_none")]
    question_text: Option<String>,
    answer_text: String,
}

/// Opens one rated answer with its texts, for the same service and behind the same door. **It authenticates nobody.**
///
/// 200 the answer; 404 `{"code":"rating_not_found"}` for an id nobody has, a rating with no texts or texts past their
/// days; 503 when the store cannot be reached.
pub async fn open_rated_answer_for_service<P: Ports>(app: Arc<App<P>>, id: uuid::Uuid) -> Response {
    #[derive(Serialize)]
    struct Code {
        code: &'static str,
    }
    match app.rated_answer_for_service(id).await {
        Ok((found, texts)) => no_store(
            StatusCode::OK,
            Opened {
                listed: found.into(),
                question_text: texts.question,
                answer_text: texts.answer,
            },
        ),
        Err(AppError::NotFound) => no_store(
            StatusCode::NOT_FOUND,
            Code {
                code: "rating_not_found",
            },
        ),
        Err(refused) => ApiError::from(refused).into_response(),
    }
}
