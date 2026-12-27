//! [`HttpRunner`]: the adapter that calls the `command-runner` service.

use std::time::Duration;

use url::Url;

use crate::{
    CommandRunner, Done, Job, MAX_WIRE_BYTES, RUN_PATH, RunError, Running, is_within_limits,
};

/// How long a connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Why an [`HttpRunner`] could not be made.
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

/// Calls the `command-runner` service. It follows no redirect and reads no proxy of the environment.
#[derive(Debug, Clone)]
pub struct HttpRunner {
    client: reqwest::Client,
    url: Url,
    timeout: Duration,
}

impl HttpRunner {
    /// A runner at `origin`, each call at most `timeout` long as a whole.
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
        let url = origin.join(RUN_PATH).map_err(|_| SettingsError::Url)?;
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .user_agent(concat!("orch-commands/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| SettingsError::Client)?;
        Ok(HttpRunner {
            client,
            url,
            timeout,
        })
    }

    async fn send(&self, job: Job) -> Result<Done, RunError> {
        if !is_within_limits(&job) {
            return Err(RunError::Refused);
        }
        let mut response = self
            .client
            .post(self.url.clone())
            .json(&job)
            .send()
            .await
            .map_err(|_| RunError::Unreachable)?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::SERVICE_UNAVAILABLE => return Err(RunError::Busy),
            reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::PAYLOAD_TOO_LARGE => {
                return Err(RunError::Refused);
            }
            _ => return Err(RunError::BadAnswer),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| RunError::Unreachable)? {
            if body.len() + chunk.len() > MAX_WIRE_BYTES {
                return Err(RunError::BadAnswer);
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Done>(&body)
            .ok()
            .and_then(Done::checked)
            .ok_or(RunError::BadAnswer)
    }
}

impl CommandRunner for HttpRunner {
    fn run(&self, job: Job) -> Running<'_> {
        Box::pin(async move {
            tokio::time::timeout(self.timeout, self.send(job))
                .await
                .unwrap_or(Err(RunError::Unreachable))
        })
    }
}
