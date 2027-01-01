//! [`ChatDocuments`] over HTTP: the server of documents gets the files of a chat, and is told that a chat is gone (ADR 0142).
//!
//! `GET` and `PUT <url>/<thread>/files/<sha256>` and `DELETE <url>/<thread>`, with the stamp that names the orchestrator and no
//! person, as [`HttpProjectDocuments`](crate::HttpProjectDocuments) has it.

use std::time::Duration;

use bytes::Bytes;
use orch_core::{ThreadId, UserId};
use orch_ports::{ChatDocument, ChatDocuments, HandedOver, StoreError, ToolServerError};
use reqwest::{RequestBuilder, Response, StatusCode, Url};
use serde::Deserialize;

use crate::McpToolClient;
use crate::stamp::{self, own_stamp};

/// How long the server may take to read a file: a book of a thousand pages is some seconds.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How long any other call may take.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The documents of chats on the server at one URL.
#[derive(Debug, Clone)]
pub struct HttpChatDocuments {
    http: reqwest::Client,
    url: Url,
}

/// What the server says of a file. It says more, which nobody here reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Facts {
    pages: u32,
    needs_ocr: u32,
}

impl From<Facts> for ChatDocument {
    fn from(facts: Facts) -> Self {
        ChatDocument {
            pages: facts.pages,
            unread_pages: facts.needs_ocr,
        }
    }
}

impl HttpChatDocuments {
    /// The documents at `url`, to which a chat's id is added as a path segment.
    ///
    /// # Errors
    /// [`ToolServerError::Misconfigured`] for a URL that takes no path, and when the HTTP client cannot be built.
    pub fn new(url: &str) -> Result<Self, ToolServerError> {
        let misconfigured = |why: &str| ToolServerError::Misconfigured(why.to_owned());
        let url = Url::parse(url)
            .ok()
            .filter(|url| !url.cannot_be_a_base())
            .ok_or_else(|| misconfigured("the address of the documents is no URL"))?;
        let http = McpToolClient::builder()
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| misconfigured("no HTTP client"))?;
        Ok(HttpChatDocuments { http, url })
    }

    fn at(&self, segments: &[&str]) -> Url {
        let mut url = self.url.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }
}

async fn send(request: RequestBuilder) -> Result<Response, StoreError> {
    request
        .headers(own_stamp())
        .send()
        .await
        .map_err(|error| StoreError::unavailable(error.without_url()))
}

fn unexpected(answer: &Response, to: &str) -> StoreError {
    StoreError::unavailable(format!(
        "the server of documents answered {} to {to}",
        answer.status().as_u16()
    ))
}

async fn document(answer: Response) -> Result<ChatDocument, StoreError> {
    let body = answer
        .bytes()
        .await
        .map_err(|error| StoreError::unavailable(error.without_url()))?;
    serde_json::from_slice::<Facts>(&body)
        .map(Into::into)
        .map_err(|_| StoreError::unavailable("the server of documents did not say what it has"))
}

impl ChatDocuments for HttpChatDocuments {
    async fn find(
        &self,
        thread: ThreadId,
        sha256: &str,
    ) -> Result<Option<ChatDocument>, StoreError> {
        let url = self.at(&[&thread.to_string(), "files", sha256]);
        let answer = send(self.http.get(url)).await?;
        match answer.status() {
            StatusCode::OK => Ok(Some(document(answer).await?)),
            StatusCode::NOT_FOUND => Ok(None),
            _ => Err(unexpected(&answer, "a question for a file")),
        }
    }

    async fn keep(
        &self,
        thread: ThreadId,
        sha256: &str,
        name: &str,
        file: Bytes,
        payer: Option<&UserId>,
    ) -> Result<HandedOver, StoreError> {
        let mut url = self.at(&[&thread.to_string(), "files", sha256]);
        url.query_pairs_mut().append_pair("name", name);
        let answer = send(
            self.http
                .put(url)
                .timeout(READ_TIMEOUT)
                .headers(payer.map(stamp::payer).unwrap_or_default())
                .body(file),
        )
        .await?;
        match answer.status() {
            StatusCode::OK => Ok(HandedOver::Kept(document(answer).await?)),
            // too large, not a kind it reads, or the chat is full
            StatusCode::UNPROCESSABLE_ENTITY
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::CONFLICT => Ok(HandedOver::Unreadable),
            _ => Err(unexpected(&answer, "a file")),
        }
    }

    async fn erase(&self, thread: ThreadId) -> Result<(), StoreError> {
        let answer = send(self.http.delete(self.at(&[&thread.to_string()]))).await?;
        // Any other answer, a 404 of a wrong address included, does not say that nothing is left.
        if answer.status() == StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(unexpected(&answer, "an erase"))
        }
    }
}
