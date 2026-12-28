//! `POST /webhooks/tasks/{task}/{trigger}`: a program of a person's starts a task of theirs (`docs/api/tasks-v1.md`, ADR 0151).
//!
//! The guard reads the body (at most 64 KiB), checks the signature against the public key the person uploaded for the trigger
//! ([`App::take_call`]) and notes the call, so that a repeat starts nothing. Only then does the handler start the run.
//!
//! The run goes on when the caller hangs up. The answer is 202 with the chat, or without it when the run takes longer to begin
//! than [`ANSWER_WAIT`] (an agent that has to wake up).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Extension, Path, Request, State};
use axum::http::header::{HOST, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use orch_api::{ApiError, Problem, SurfaceRoutes, run_problem};
use orch_app::{App, CallRefusal, MAX_CALL_BYTES, TakenCall};
use orch_cell::Cell;
use orch_core::{ScheduleId, TriggerId};
use orch_ports::Ports;
use orch_signed_call::Incoming;
use serde::Serialize;

use crate::wire::{DEFAULT_REQUEST_TIMEOUT, RefusalLog, read_limited};

/// The route.
pub const PATH: &str = "/webhooks/tasks/{task}/{trigger}";
/// How long a caller waits for the chat's id.
pub const ANSWER_WAIT: Duration = Duration::from_secs(20);
/// What a caller over the hour's calls is told to wait.
const RETRY_SECS: u64 = 600;

struct State_<P: Ports> {
    app: Arc<App<P>>,
    refusals: RefusalLog,
}

/// The call the guard let in: the handler takes it out.
#[derive(Clone)]
struct Taken(Arc<Cell<Option<TakenCall>>>);

/// The route, as a machine route: no identity layer, its own guard.
pub fn routes<P: Ports>(app: Arc<App<P>>) -> SurfaceRoutes {
    let state = Arc::new(State_ {
        app,
        refusals: RefusalLog::new(PATH),
    });
    let router = Router::new()
        .route(PATH, post(start::<P>))
        .with_state(Arc::clone(&state));
    SurfaceRoutes::new().machine(router, from_fn_with_state(state, guard::<P>))
}

async fn guard<P: Ports>(
    State(state): State<Arc<State_<P>>>,
    Path((task, trigger)): Path<(String, String)>,
    request: Request,
    next: Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let read = read_limited(&parts.headers, body, MAX_CALL_BYTES);
    let body = match tokio::time::timeout(DEFAULT_REQUEST_TIMEOUT, read).await {
        Ok(Ok(body)) => body,
        Ok(Err(problem)) => return state.refusals.refused(problem).into_response(),
        Err(_) => {
            let late = "the request did not arrive in time";
            return state
                .refusals
                .refuse(StatusCode::REQUEST_TIMEOUT, late)
                .into_response();
        }
    };
    let taken = {
        let header = |name: &str| joined(&parts.headers, name);
        let authority = parts
            .uri
            .authority()
            .map(|a| a.as_str().to_owned())
            .or_else(|| header(HOST.as_str()));
        let call = Incoming {
            method: parts.method.as_str(),
            path: parts.uri.path(),
            authority: authority.as_deref(),
            header: &header,
            body: &body,
        };
        match (ScheduleId::parse(&task).ok(), TriggerId::parse(&trigger)) {
            (Some(task), Some(trigger)) => state.app.take_call(&task, &trigger, &call).await,
            _ => Err(CallRefusal::NotFound),
        }
    };
    match taken {
        Ok(call) => {
            parts
                .extensions
                .insert(Taken(Arc::new(Cell::new(Some(call)))));
            next.run(Request::from_parts(parts, axum::body::Body::empty()))
                .await
        }
        Err(refusal) => {
            tracing::debug!(route = PATH, reason = %refusal, "a call to a task was refused");
            problem_of(refusal).into_response()
        }
    }
}

/// The value of a header; several of one name are joined, as RFC 9421 signs them.
fn joined(headers: &HeaderMap, name: &str) -> Option<String> {
    let values: Option<Vec<&str>> = headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().ok().map(str::trim))
        .collect();
    values
        .filter(|values| !values.is_empty())
        .map(|values| values.join(", "))
}

fn problem_of(refusal: CallRefusal) -> Response {
    let said = refusal.to_string();
    let problem = |status, code: &str| Problem::new(status, said.clone()).with_code(code);
    match refusal {
        CallRefusal::NotFound => problem(StatusCode::NOT_FOUND, "not_found").into_response(),
        CallRefusal::Signature(_) => {
            problem(StatusCode::UNAUTHORIZED, "bad_signature").into_response()
        }
        CallRefusal::Repeated => problem(StatusCode::CONFLICT, "call_repeated").into_response(),
        CallRefusal::TooMany => {
            let problem = problem(StatusCode::TOO_MANY_REQUESTS, "too_many_calls");
            let mut response = problem.into_response();
            let wait = HeaderValue::from(RETRY_SECS);
            response.headers_mut().insert(RETRY_AFTER, wait);
            response
        }
        CallRefusal::NotText => problem(StatusCode::BAD_REQUEST, "not_text").into_response(),
        CallRefusal::Unavailable => {
            problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response()
        }
        CallRefusal::Run(refusal) => run_problem(refusal).into_response(),
    }
}

/// The body of a 202.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Accepted {
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
}

async fn start<P: Ports>(
    State(state): State<Arc<State_<P>>>,
    taken: Option<Extension<Taken>>,
) -> Result<Response, ApiError> {
    // Reached without the guard: refuse rather than start what nobody checked.
    let Some(call) = taken.and_then(|Extension(taken)| taken.0.with(Option::take)) else {
        tracing::error!(
            route = PATH,
            "the call of a task was handled without its guard"
        );
        return Err(Problem::new(StatusCode::UNAUTHORIZED, "not verified").into());
    };
    let app = Arc::clone(&state.app);
    let run = tokio::spawn(async move { app.run_call(call).await });
    let thread_id = match tokio::time::timeout(ANSWER_WAIT, run).await {
        Ok(Ok(outcome)) => Some(outcome.map_err(run_problem)?.to_string()),
        Ok(Err(stopped)) => {
            tracing::error!(error = %stopped, "the run of a call stopped");
            return Err(Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error").into());
        }
        Err(_) => None,
    };
    let accepted = axum::Json(Accepted { thread_id });
    Ok((StatusCode::ACCEPTED, accepted).into_response())
}
