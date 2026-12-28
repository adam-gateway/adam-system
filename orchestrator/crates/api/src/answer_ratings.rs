//! The handlers behind the procedures `rateAnswer` and `listAnswerRatings` (`schema/chat/answer_ratings.cstack`), and
//! the counts a service reads. The procedures are the API (ADR 0133: procedures, not REST).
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
use orch_ports::{AnswerThumb, Ports, Principal};
use serde::{Deserialize, Serialize};

use crate::ApiState;
use crate::extract::ApiJson;
use crate::links::no_store;
use crate::problem::ApiError;
use crate::routes::parse_thread_id;

type ApiResult<T> = Result<T, ApiError>;

/// Contract `RateAnswerRequest`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    thumb: Option<String>,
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
        .rate_answer(&principal, thread, &message_id, thumb)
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
