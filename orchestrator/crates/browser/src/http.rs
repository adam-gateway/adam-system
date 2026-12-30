//! [`HttpBrowser`]: the adapter that calls the `browser-runner` service.

use std::time::Duration;

use url::Url;

use crate::{Answer, Browser, BrowserError, CALL_PATH, Call, Calling, MAX_WIRE_BYTES};

/// How long a connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Why an [`HttpBrowser`] could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The URL is not an `http` or `https` origin.
    #[error(
        "the URL must be http or https with a host, and no credentials, path, query or fragment"
    )]
    Url,
    /// The HTTP client could not be built.
    #[error("the HTTP client could not be built")]
    Client,
}

/// Calls the `browser-runner` service. It follows no redirect and reads no proxy of the environment.
#[derive(Debug, Clone)]
pub struct HttpBrowser {
    client: reqwest::Client,
    url: Url,
    timeout: Duration,
}

impl HttpBrowser {
    /// The service at `origin`, each call at most `timeout` long as a whole.
    ///
    /// # Errors
    /// [`SettingsError`].
    pub fn new(origin: &Url, timeout: Duration) -> Result<Self, SettingsError> {
        let plain = matches!(origin.scheme(), "http" | "https")
            && origin.has_host()
            && origin.username().is_empty()
            && origin.password().is_none()
            && origin.path() == "/"
            && origin.query().is_none()
            && origin.fragment().is_none();
        if !plain {
            return Err(SettingsError::Url);
        }
        let url = origin.join(CALL_PATH).map_err(|_| SettingsError::Url)?;
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent(concat!("orch-browser/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| SettingsError::Client)?;
        Ok(HttpBrowser {
            client,
            url,
            timeout,
        })
    }

    async fn send(&self, call: Call) -> Result<Answer, BrowserError> {
        let mut response = self
            .client
            .post(self.url.clone())
            .json(&call)
            .send()
            .await
            .map_err(|_| BrowserError::Unreachable)?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(BrowserError::Busy),
            reqwest::StatusCode::CONFLICT => return Err(BrowserError::NoPage),
            reqwest::StatusCode::GONE => return Err(BrowserError::Ended),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::PAYLOAD_TOO_LARGE => {
                return Err(BrowserError::Refused);
            }
            _ => return Err(BrowserError::BadAnswer),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| BrowserError::Unreachable)?
        {
            if body.len() + chunk.len() > MAX_WIRE_BYTES {
                return Err(BrowserError::BadAnswer);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Answer>(&body)
            .ok()
            .and_then(Answer::checked)
            .ok_or(BrowserError::BadAnswer)
    }
}

impl Browser for HttpBrowser {
    fn call(&self, call: Call) -> Calling<'_> {
        Box::pin(async move {
            tokio::time::timeout(self.timeout, self.send(call))
                .await
                .unwrap_or(Err(BrowserError::Unreachable))
        })
    }
}
