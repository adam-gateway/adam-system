//! The door of the thumbs on answers, on the internal listener only:
//!
//! - `GET /internal/answer-ratings` says how many answers of each model were rated up and down;
//! - `GET /internal/rated-answers` lists the ones whose question and answer the person shared, without the texts;
//! - `GET /internal/rated-answers/{id}` opens one with its texts.
//!
//! The reader is the one of the reports on an answer ([`crate::report_router`]): the service of an operator's staff
//! console, with one token and no role. No answer names a person or a thread.
//!
//! | Caller | Answer |
//! |---|---|
//! | the report reader (`SharedTokens::with_report_reader`) | what `count`, `list` or `open` answers |
//! | any other caller the listener knows | `404 not_found`: for them there is no such route |
//! | no token, or one nobody holds | `401 unauthenticated` |
//!
//! `days` is 1 to [`MAX_RATING_DAYS`], and [`DEFAULT_DAYS`] when absent; anything else is `422 invalid_days`. `after`
//! and `limit` are those of the reports, and `thumb` is `up` or `down`; anything else is `422 invalid_page`. An `{id}`
//! that is no UUID is `404 rating_not_found`. Nothing here logs.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use orch_ports::AnswerThumb;
use serde::Deserialize;
use uuid::Uuid;

use crate::report_route::{ReportPageAsk, parse, refused};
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

/// The page of rated answers the report reader asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatedPageAsk {
    /// Only those with this thumb.
    pub thumb: Option<AnswerThumb>,
    /// Which page.
    pub page: ReportPageAsk,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RatedPage {
    thumb: Option<String>,
    after: Option<String>,
    limit: Option<u32>,
}

/// The routes over `count`, which gets the days back, `list` and `open`, for the one caller `auth` knows as
/// [`orch_ports::RunCaller::ReportReader`].
pub fn rating_router<A, C, CR, L, LR, O, OR>(auth: Arc<A>, count: C, list: L, open: O) -> Router
where
    A: RunCallerAuth,
    C: Fn(u32) -> CR + Clone + Send + Sync + 'static,
    CR: Future<Output = Response> + Send + 'static,
    L: Fn(RatedPageAsk) -> LR + Clone + Send + Sync + 'static,
    LR: Future<Output = Response> + Send + 'static,
    O: Fn(Uuid) -> OR + Clone + Send + Sync + 'static,
    OR: Future<Output = Response> + Send + 'static,
{
    let counts = Router::new()
        .route("/internal/answer-ratings", get(ask::<A, C, CR>))
        .with_state((Arc::clone(&auth), count));
    let lists = Router::new()
        .route("/internal/rated-answers", get(ask_page::<A, L, LR>))
        .with_state((Arc::clone(&auth), list));
    let opens = Router::new()
        .route("/internal/rated-answers/{id}", get(ask_one::<A, O, OR>))
        .with_state((auth, open));
    counts.merge(lists).merge(opens)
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

async fn ask_page<A, F, R>(
    State((auth, list)): State<(Arc<A>, F)>,
    headers: HeaderMap,
    page: Result<Query<RatedPage>, QueryRejection>,
) -> Response
where
    A: RunCallerAuth,
    F: Fn(RatedPageAsk) -> R + Clone + Send + Sync + 'static,
    R: Future<Output = Response> + Send + 'static,
{
    if let Some(refusal) = refused(&*auth, &headers) {
        return refusal;
    }
    match page.ok().and_then(|Query(page)| rated_page(&page)) {
        Some(page) => list(page).await,
        None => refuse(StatusCode::UNPROCESSABLE_ENTITY, "invalid_page"),
    }
}

fn rated_page(page: &RatedPage) -> Option<RatedPageAsk> {
    let thumb = match page.thumb.as_deref() {
        Some(word) => Some(AnswerThumb::parse(word)?),
        None => None,
    };
    let page = parse(page.after.as_deref(), page.limit)?;
    Some(RatedPageAsk { thumb, page })
}

async fn ask_one<A, F, R>(
    State((auth, open)): State<(Arc<A>, F)>,
    headers: HeaderMap,
    id: Result<Path<Uuid>, PathRejection>,
) -> Response
where
    A: RunCallerAuth,
    F: Fn(Uuid) -> R + Clone + Send + Sync + 'static,
    R: Future<Output = Response> + Send + 'static,
{
    if let Some(refusal) = refused(&*auth, &headers) {
        return refusal;
    }
    match id {
        Ok(Path(id)) => open(id).await,
        Err(_) => refuse(StatusCode::NOT_FOUND, "rating_not_found"),
    }
}
