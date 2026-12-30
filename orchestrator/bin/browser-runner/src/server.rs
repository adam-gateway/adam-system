//! The HTTP side: a call in, an answer out.

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Json, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use orch_browser::{BrowserError, CALL_PATH, Call, MAX_CALL_BYTES, is_key};

use crate::pool::Pool;

/// The routes over `pool`.
pub fn routes(pool: Arc<Pool>) -> Router {
    Router::new()
        .route(CALL_PATH, post(call))
        .layer(DefaultBodyLimit::max(MAX_CALL_BYTES))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(pool)
}

async fn call(State(pool): State<Arc<Pool>>, Json(mut call): Json<Call>) -> Response {
    let arguments = call.tool.arguments(std::mem::take(&mut call.arguments));
    let (Some(arguments), true) = (arguments, is_key(&call.browser) && is_key(&call.person)) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    call.arguments = arguments;
    let tool = call.tool.name();
    let began = std::time::Instant::now();
    // in a task of its own: a caller that goes away leaves no answer in the pipe for the next call
    let answer = tokio::spawn(pool.call(call)).await;
    let status = match answer {
        Ok(Ok(answer)) => {
            // never an address, a word of the page or a key: they are a person's
            tracing::info!(
                tool,
                failed = answer.failed,
                millis = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
                "a call ended"
            );
            return Json(answer).into_response();
        }
        Ok(Err(BrowserError::Busy)) => StatusCode::SERVICE_UNAVAILABLE,
        Ok(Err(BrowserError::NoPage)) => StatusCode::CONFLICT,
        Ok(Err(BrowserError::Ended)) => StatusCode::GONE,
        Ok(Err(_)) | Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    tracing::info!(tool, status = status.as_u16(), "a call had no answer");
    status.into_response()
}
