//! [`HttpKeyPayer`]: the [`KeyPayer`] of API keys over the model gateway's internal route,
//! `PUT /internal/keys/{key}/pledge` with the statement and the person's subject. 204 is taken, 400 and 422 are refused
//! (asking again would not help), 409 means that a newer one is held, and any other answer is `Unavailable`. The same
//! statement may be sent again, so the call is retried once.
//!
//! `POST /internal/keys/{key}/pledge/check` with the statement asks whether it still holds: 204 it does, 422 it was ended or a
//! newer one is held, and any other answer, the 404 of a gateway without the route included, is `Unavailable`.

use orch_core::EdgeKeyId;
use orch_leaf::Signing;
use orch_ports::{KeyPayer, KeyPayerError};
use reqwest::{Method, StatusCode};

use crate::client::{BuildError, CheckBody, Client, Down, GatewayConfig, KeepBody, cbor, refused};

/// The gateway's route of a key's pledge, as a port.
pub struct HttpKeyPayer {
    client: Client,
}

impl std::fmt::Debug for HttpKeyPayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpKeyPayer")
    }
}

impl From<Down> for KeyPayerError {
    fn from(_: Down) -> Self {
        KeyPayerError::Unavailable
    }
}

impl HttpKeyPayer {
    /// An adapter for `cfg`, signing with `signing` (`None`: nothing is sent).
    ///
    /// # Errors
    /// [`BuildError`].
    pub fn new(cfg: &GatewayConfig, signing: Option<Signing>) -> Result<Self, BuildError> {
        Client::new(cfg, signing).map(|client| Self { client })
    }
}

impl KeyPayer for HttpKeyPayer {
    async fn keep(
        &self,
        key: &EdgeKeyId,
        subject: &str,
        statement: &str,
    ) -> Result<(), KeyPayerError> {
        let url = self.client.url(&["keys", key.as_str(), "pledge"], None)?;
        let body = cbor(&KeepBody {
            statement,
            owner_subject: subject,
        })?;
        let answer = self
            .client
            .send_again(Method::PUT, &url, Some(body))
            .await?;
        match answer.status {
            StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNPROCESSABLE_ENTITY | StatusCode::BAD_REQUEST => {
                Err(KeyPayerError::Refused)
            }
            StatusCode::CONFLICT => Err(KeyPayerError::Stale),
            other => Err(refused(other, "a key's pledge was not answered").into()),
        }
    }

    async fn check(&self, key: &EdgeKeyId, statement: &str) -> Result<(), KeyPayerError> {
        let segments = ["keys", key.as_str(), "pledge", "check"];
        let url = self.client.url(&segments, None)?;
        let body = cbor(&CheckBody { statement })?;
        let answer = self
            .client
            .send_again(Method::POST, &url, Some(body))
            .await?;
        match answer.status {
            StatusCode::NO_CONTENT => Ok(()),
            StatusCode::UNPROCESSABLE_ENTITY => Err(KeyPayerError::Refused),
            other => Err(refused(other, "whether a key's pledge holds was not answered").into()),
        }
    }
}
