//! `HttpBrowser` against a server that answers what a compromised or a broken one might.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::post;
use orch_browser::testkit::call;
use orch_browser::{Browser as _, BrowserError, CALL_PATH, Call, HttpBrowser, Tool};
use serde_json::json;
use url::Url;

async fn browser(status: StatusCode, body: &'static str, wait: Duration) -> HttpBrowser {
    let app = Router::new().route(
        CALL_PATH,
        post(move || async move {
            tokio::time::sleep(wait).await;
            (status, body)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    HttpBrowser::new(&Url::parse(&origin).unwrap(), Duration::from_millis(500)).unwrap()
}

fn back() -> Call {
    call(1, Tool::Back, &json!({}))
}

#[tokio::test]
async fn each_answer_is_a_result_or_a_named_error() {
    for (status, body, expected) in [
        (StatusCode::OK, r#"{"text":"a"}"#, Ok("a".to_owned())),
        (
            StatusCode::OK,
            r#"{"text":"a","picture":"aGk="}"#,
            Err(BrowserError::BadAnswer),
        ),
        (StatusCode::OK, "hello", Err(BrowserError::BadAnswer)),
        (StatusCode::SERVICE_UNAVAILABLE, "", Err(BrowserError::Busy)),
        (StatusCode::CONFLICT, "", Err(BrowserError::NoPage)),
        (StatusCode::GONE, "", Err(BrowserError::Ended)),
        (StatusCode::BAD_REQUEST, "", Err(BrowserError::Refused)),
        (StatusCode::FOUND, "", Err(BrowserError::BadAnswer)),
    ] {
        let answer = browser(status, body, Duration::ZERO)
            .await
            .call(back())
            .await;
        assert_eq!(
            answer.map(|answer| answer.text),
            expected,
            "{status} {body}"
        );
    }
}

#[tokio::test]
async fn a_silent_or_absent_service_is_unreachable() {
    let slow = browser(StatusCode::OK, "{}", Duration::from_secs(30)).await;
    assert_eq!(slow.call(back()).await, Err(BrowserError::Unreachable));
    let nobody = HttpBrowser::new(
        &Url::parse("http://127.0.0.1:1").unwrap(),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(nobody.call(back()).await, Err(BrowserError::Unreachable));
}

#[test]
fn only_an_origin_is_an_address() {
    let new = |url: &str| HttpBrowser::new(&Url::parse(url).unwrap(), Duration::from_secs(1));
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
