//! The service: takes a job, hands it to a process of its own, and gives back what that process wrote.
//!
//! This process never reads a job: it counts its bytes and passes them on. What reads a stranger's words is thrown away.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::{get, post};
use orch_commands::{Done, MAX_WIRE_BYTES, RUN_PATH, Stopped};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::sync::Semaphore;

/// How long a request waits for a place before it is told that there is none.
const PLACE_WAIT: Duration = Duration::from_secs(5);
/// How long the body of a request may take to arrive.
const BODY_WAIT: Duration = Duration::from_secs(10);
/// How long a process may live. The shell stops a command before this.
const PROCESS_TIME: Duration = Duration::from_secs(20);

/// What a process ended with when it broke before it ran the command: a job it would not take.
const REFUSED: i32 = 1;

struct Runner {
    places: Semaphore,
}

/// The routes, with at most `places` commands at once.
pub fn routes(places: usize) -> Router {
    let runner = Arc::new(Runner {
        places: Semaphore::new(places),
    });
    Router::new()
        .route(RUN_PATH, post(run))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(runner)
}

async fn run(State(runner): State<Arc<Runner>>, request: Request) -> Response {
    // the place comes before the body, so that a crowd holds no memory while it waits
    let Ok(Ok(_place)) = tokio::time::timeout(PLACE_WAIT, runner.places.acquire()).await else {
        tracing::warn!("every place is taken");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let body = to_bytes(request.into_body(), MAX_WIRE_BYTES);
    let job = match tokio::time::timeout(BODY_WAIT, body).await {
        Ok(Ok(job)) => job,
        Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let began = std::time::Instant::now();
    let (outcome, response) = match in_a_process(job).await {
        Ok(Ended::Answered(answer)) => ("answered", json(answer)),
        Ok(Ended::Refused) => ("refused", StatusCode::BAD_REQUEST.into_response()),
        Ok(Ended::Stopped(why)) => (
            "stopped",
            json(serde_json::to_vec(&Done::stopped(why)).unwrap_or_default()),
        ),
        Err(error) => {
            tracing::error!(%error, "a process could not be run");
            ("failed", StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
    };
    // never the command, a name or an output: they are a person's
    tracing::info!(
        outcome,
        millis = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
        "a command ended"
    );
    response
}

fn json(body: Vec<u8>) -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(body),
    )
        .into_response()
}

enum Ended {
    Answered(Vec<u8>),
    Refused,
    Stopped(Stopped),
}

/// Runs `job` in a new process and kills it when it is over its time, or when the caller went away.
async fn in_a_process(job: Bytes) -> std::io::Result<Ended> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("exec")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(std::io::Error::other("the process has no pipes"));
    };
    let whole = async {
        // a process that died does not read to the end: its status says why
        let _ = input.write_all(&job).await;
        drop(input);
        let mut answer = Vec::new();
        output
            .take(MAX_WIRE_BYTES as u64 + 1)
            .read_to_end(&mut answer)
            .await?;
        if answer.len() > MAX_WIRE_BYTES {
            return Ok(Ended::Stopped(Stopped::Limit));
        }
        let status = child.wait().await?;
        Ok(match status.code() {
            Some(0) => Ended::Answered(answer),
            Some(REFUSED) => Ended::Refused,
            // killed by a limit of the system, or it gave up for want of memory
            _ => Ended::Stopped(Stopped::Limit),
        })
    };
    tokio::time::timeout(PROCESS_TIME, whole)
        .await
        .unwrap_or(Ok(Ended::Stopped(Stopped::Time)))
}
