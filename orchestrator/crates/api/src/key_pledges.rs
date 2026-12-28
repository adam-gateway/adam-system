//! `/api/me/key-pledges`: what a person signed for their API keys (ADR 0141), over [`orch_app::App`]. The procedures are
//! the API; these routes are the implementation they forward to.
//!
//! | Route | Procedure | Success |
//! |---|---|---|
//! | `GET /api/me/key-pledges` | `listKeyPledges` | 200, an array of lines |
//! | `PUT /api/me/key-pledges/{keyId}` | `putKeyPledge` | 200 the line |
//!
//! Every answer is `Cache-Control: no-store`. A line has no field for the statement or the device, and neither is logged.

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, put};
use axum::{Extension, Router};
use orch_core::{KeptKeyPledge, KeyPledgeRefusal, Micros};
use orch_ports::{Ports, Principal};
use serde::{Deserialize, Serialize};

use crate::ApiState;
use crate::links::no_store;
use crate::problem::{ApiError, Problem};
use crate::projects::read;

/// The problem of a refusal. The sentences hold no word of a statement.
pub(crate) fn key_pledge_problem(refusal: KeyPledgeRefusal) -> (Problem, Option<u64>) {
    use KeyPledgeRefusal as R;
    let (status, retry) = match refusal {
        R::Off | R::TasksOff => (StatusCode::NOT_FOUND, None),
        R::Forbidden | R::Missing => (StatusCode::FORBIDDEN, None),
        R::BadStatement => (StatusCode::UNPROCESSABLE_ENTITY, None),
        R::StaleRevision | R::TooMany | R::Busy => (StatusCode::CONFLICT, None),
        R::Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            Some(crate::problem::RETRY_AFTER_UNAVAILABLE),
        ),
    };
    let problem = Problem::new(status, refusal.to_string()).with_code(refusal.code());
    (problem, retry)
}

/// The routes.
pub(crate) fn routes<P: Ports, S: Clone + Send + Sync + 'static>(state: ApiState<P>) -> Router<S> {
    Router::new()
        .route("/api/me/key-pledges", get(list::<P>))
        .route("/api/me/key-pledges/{keyId}", put(keep::<P>))
        .with_state(state)
}

/// Contract `PutKeyPledgeRequest`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBody {
    statement: String,
}

/// Contract `KeyPledgeLine`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Line<'a> {
    key_id: &'a str,
    revision: u64,
    monthly_limit: String,
    currency: &'a str,
    ends_at: String,
    signed_at: String,
}

impl<'a> Line<'a> {
    fn of(kept: &'a KeptKeyPledge) -> Self {
        Line {
            key_id: kept.key.as_str(),
            revision: kept.revision,
            monthly_limit: Micros::new(u128::from(kept.monthly_limit)).to_string(),
            currency: &kept.currency,
            ends_at: kept.ends_at.to_string(),
            signed_at: kept.signed_at.to_string(),
        }
    }
}

/// `GET /api/me/key-pledges`: what the caller signed, those that ended included.
async fn list<P: Ports>(
    State(state): State<ApiState<P>>,
    Extension(principal): Extension<Principal>,
) -> Result<Response, ApiError> {
    let kept = state.app.list_key_pledges(&principal).await?;
    let lines: Vec<Line<'_>> = kept.iter().map(Line::of).collect();
    Ok(no_store(StatusCode::OK, lines))
}

/// `PUT /api/me/key-pledges/{keyId}`: keeps what the caller's device signed for the key, in place of an older one.
async fn keep<P: Ports>(
    State(state): State<ApiState<P>>,
    Path(key): Path<String>,
    Extension(principal): Extension<Principal>,
    request: Request,
) -> Result<Response, ApiError> {
    let body: PutBody = read(request).await?;
    let kept = state
        .app
        .put_key_pledge(&principal, &key, &body.statement)
        .await?;
    Ok(no_store(StatusCode::OK, Line::of(&kept)))
}
