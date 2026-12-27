//! `HttpRunner` against a server that answers what a compromised or a broken one might.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use orch_commands::{
    CommandRunner as _, HttpRunner, Job, MAX_INPUT_BYTES, RUN_PATH, RunError, WorkFile,
};
use url::Url;

async fn runner(status: StatusCode, body: &'static str, wait: Duration) -> HttpRunner {
    let app = Router::new().route(
        RUN_PATH,
        post(move || async move {
            tokio::time::sleep(wait).await;
            (status, body)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    HttpRunner::new(&Url::parse(&origin).unwrap(), Duration::from_millis(500)).unwrap()
}

fn ls() -> Job {
    Job {
        command: "ls".into(),
        files: vec![],
    }
}

#[tokio::test]
async fn each_answer_is_a_result_or_a_named_error() {
    let ok = r#"{"exitCode":0,"stdout":"a","stderr":""}"#;
    let path = r#"{"exitCode":0,"stdout":"","stderr":"","files":[{"name":"../x","data":"aGk="}]}"#;
    for (status, body, expected) in [
        (StatusCode::OK, ok, Ok("a".to_owned())),
        (StatusCode::OK, path, Err(RunError::BadAnswer)),
        (StatusCode::OK, "hello", Err(RunError::BadAnswer)),
        (StatusCode::SERVICE_UNAVAILABLE, "", Err(RunError::Busy)),
        (StatusCode::PAYLOAD_TOO_LARGE, "", Err(RunError::Refused)),
        (StatusCode::FOUND, "", Err(RunError::BadAnswer)),
    ] {
        let answer = runner(status, body, Duration::ZERO).await.run(ls()).await;
        assert_eq!(answer.map(|done| done.stdout), expected, "{status} {body}");
    }
}

#[tokio::test]
async fn a_silent_or_absent_service_is_unreachable_and_a_job_too_large_is_never_sent() {
    let slow = runner(StatusCode::OK, "{}", Duration::from_secs(30)).await;
    assert_eq!(slow.run(ls()).await, Err(RunError::Unreachable));
    let nobody = HttpRunner::new(
        &Url::parse("http://127.0.0.1:1").unwrap(),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(nobody.run(ls()).await, Err(RunError::Unreachable));
    let heavy = Job {
        command: "ls".into(),
        files: vec![WorkFile {
            name: "a".into(),
            data: vec![0; MAX_INPUT_BYTES + 1],
        }],
    };
    assert_eq!(nobody.run(heavy).await, Err(RunError::Refused));
}

#[test]
fn only_an_origin_is_an_address() {
    let new = |url: &str| HttpRunner::new(&Url::parse(url).unwrap(), Duration::from_secs(1));
    assert!(new("http://runner:8080").is_ok());
    for bad in [
        "ftp://runner",
        "http://u:p@runner",
        "http://runner/x",
        "http://runner?x=1",
    ] {
        assert!(new(bad).is_err(), "{bad}");
    }
}
