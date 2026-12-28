//! The door of the counts of thumbs, on the internal listener only: `GET /internal/answer-ratings` says how many
//! answers of each model were rated up and down.
//!
//! The reader is the one of the reports on an answer ([`crate::report_router`]): the service of an operator's staff
//! console, with one token and no role. The answer holds counts and model names, and no person, thread or text.
//!
//! | Caller | Answer |
//! |---|---|
//! | the report reader (`SharedTokens::with_report_reader`) | what `count` answers |
//! | any other caller the listener knows | `404 not_found`: for them there is no such route |
//! | no token, or one nobody holds | `401 unauthenticated` |
//!
//! `days` is 1 to [`MAX_RATING_DAYS`], and [`DEFAULT_DAYS`] when absent. Anything else is `422 invalid_days`. Nothing
//! here logs.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use serde::Deserialize;

use crate::report_route::refused;
use crate::routes::{RunCallerAuth, refuse};

/// The most days back a count reaches.
pub const MAX_RATING_DAYS: u32 = 365;
/// The days of a count that names none.
const DEFAULT_DAYS: u32 = 30;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    days: Option<u32>,
}

/// The route over `count`, which gets the days back, for the one caller `auth` knows as
/// [`orch_ports::RunCaller::ReportReader`].
pub fn rating_router<A, C, R>(auth: Arc<A>, count: C) -> Router
where
    A: RunCallerAuth,
    C: Fn(u32) -> R + Clone + Send + Sync + 'static,
    R: Future<Output = Response> + Send + 'static,
{
    Router::new()
        .route("/internal/answer-ratings", get(ask::<A, C, R>))
        .with_state((auth, count))
}

async fn ask<A, C, R>(
    State((auth, count)): State<(Arc<A>, C)>,
    headers: HeaderMap,
    asked: Result<Query<Asked>, QueryRejection>,
) -> Response
where
    A: RunCallerAuth,
    C: Fn(u32) -> R + Clone + Send + Sync + 'static,
    R: Future<Output = Response> + Send + 'static,
{
    if let Some(refusal) = refused(&*auth, &headers) {
        return refusal;
    }
    match asked.map(|Query(asked)| asked.days.unwrap_or(DEFAULT_DAYS)) {
        Ok(days) if (1..=MAX_RATING_DAYS).contains(&days) => count(days).await,
        _ => refuse(StatusCode::UNPROCESSABLE_ENTITY, "invalid_days"),
    }
}
