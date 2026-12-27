//! A person's GitHub, linked through a GitHub App of their own (ADR 0131 decision 8): the [`LinkFlow`] over the
//! platform's workload routes `/v1/github-apps/flows` and `/v1/github-apps/of`.
//!
//! The platform makes the App from a manifest and keeps its key. Nothing here holds a token or a key: the answers
//! are ids, a slug and a login. So there is no lease to hand out, and [`LinkFlow::lease`] is always
//! [`LinkFlowError::NotConfigured`].
//!
//! GitHub takes a manifest as a form post, never in an address. `begin` therefore sends the person to the client's
//! own page, `connect_page`, with the post address and the manifest in the fragment (which no server sees); that
//! page posts them. A person who has an App already is sent to the page where they install it.
//!
//! [`LinkFlow::of_agent`] is the same for an App of one agent's own, which the platform prefers to the person's:
//! the bodies name the agent as `kombi`, and the App is at `/v1/github-apps/kombis/{kombi}`. A platform before 0.27
//! knows neither: it refuses the bodies, and has no App at that path.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use orch_core::{AgentId, UserId};
use orch_ports::{
    AccountLink, ExternalId, ExternalLogin, LinkFlow, LinkFlowError, LinkProvider, LinkRemoved,
    LinkStart, LinkState, TokenLease,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use url::Url;

use crate::{BuildError, PlatformProvisioner};

/// How long a person may take on GitHub's page: the platform's `state` lasts ten minutes.
const FLOW_LASTS: SignedDuration = SignedDuration::from_mins(10);

/// [`LinkFlow`] over the platform's GitHub Apps. See the module's docs.
#[derive(Clone)]
pub struct PlatformGithubLinks {
    platform: Arc<PlatformProvisioner>,
    connect_page: Url,
    return_url: String,
    /// The agent whose own App this is about; `None`: the person's.
    kombi: Option<AgentId>,
}

/// The App of a person, as the platform answers it.
struct App {
    link: AccountLink,
    install_url: String,
}

fn unavailable(detail: &'static str) -> LinkFlowError {
    LinkFlowError::Unavailable { detail }
}

impl PlatformGithubLinks {
    /// Links through `platform`. `connect_page` is the client's page that posts the manifest, `return_url` the one
    /// address the browser comes back to: the platform's `githubApp.returnUrl`, exactly.
    ///
    /// # Errors
    /// [`BuildError::BadUrl`] when `connect_page` is not an absolute `http(s)` address with a host.
    pub fn new(
        platform: Arc<PlatformProvisioner>,
        connect_page: &str,
        return_url: &str,
    ) -> Result<Self, BuildError> {
        let connect_page = Url::parse(connect_page)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
            .ok_or(BuildError::BadUrl)?;
        Ok(Self {
            platform,
            connect_page,
            return_url: return_url.to_owned(),
            kombi: None,
        })
    }

    fn url(&self, path: &[&str]) -> Result<Url, LinkFlowError> {
        let mut url = self.platform.base.clone();
        url.path_segments_mut()
            .map_err(|()| unavailable("the platform URL cannot take a path"))?
            .pop_if_empty()
            .extend(["v1", "github-apps"])
            .extend(path);
        Ok(url)
    }

    fn url_of(&self, owner: &UserId) -> Result<Url, LinkFlowError> {
        let mut url = match &self.kombi {
            Some(kombi) => self.url(&["kombis", kombi.as_str()])?,
            None => self.url(&["of"])?,
        };
        url.query_pairs_mut().append_pair("person", owner.as_str());
        Ok(url)
    }

    /// `body` for the person's App, and with the agent's name for one of its own.
    fn about(&self, mut body: Value) -> Value {
        if let Some(kombi) = &self.kombi {
            body["kombi"] = json!(kombi.as_str());
        }
        body
    }

    async fn ask(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value), LinkFlowError> {
        let response = self
            .platform
            .send(method, url, &[], body)
            .await
            .map_err(|_| unavailable("the platform did not answer about a GitHub App"))?;
        let status = response.status();
        if !status.is_success() {
            return Ok((status, Value::Null));
        }
        let body = response
            .json()
            .await
            .map_err(|_| unavailable("the platform's answer about a GitHub App is not JSON"))?;
        Ok((status, body))
    }

    async fn app(&self, owner: &UserId) -> Result<Option<App>, LinkFlowError> {
        match self.ask(Method::GET, self.url_of(owner)?, None).await? {
            (StatusCode::OK, body) => app_of(owner, &body).map(Some),
            (StatusCode::NOT_FOUND, _) => Ok(None),
            _ => Err(unavailable("the platform refused to say a GitHub App")),
        }
    }
}

/// The App in `body`, or an error for an answer that is not one.
fn app_of(owner: &UserId, body: &Value) -> Result<App, LinkFlowError> {
    let read = || {
        let made = i64::try_from(body.get("createdAt")?.as_u64()?).ok()?;
        let made = Timestamp::from_second(made).ok()?;
        Some(App {
            link: AccountLink::from_stored(
                owner.clone(),
                LinkProvider::GitHub,
                ExternalId::new(body.get("appId")?.as_u64()?),
                ExternalLogin::new(body.get("owner")?.as_str()?).ok()?,
                LinkState::Linked,
                made,
                made,
            ),
            install_url: web_address(body.get("installUrl")?)?,
        })
    };
    read().ok_or_else(|| unavailable("the platform's answer is not a GitHub App"))
}

/// An address a browser may be sent to: absolute `http(s)`, with a host.
fn web_address(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    Url::parse(raw)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        .then(|| raw.to_owned())
}

fn github_only(provider: LinkProvider) -> Result<(), LinkFlowError> {
    match provider {
        LinkProvider::GitHub => Ok(()),
        _ => Err(LinkFlowError::NotConfigured),
    }
}

impl LinkFlow for PlatformGithubLinks {
    fn providers(&self) -> Vec<LinkProvider> {
        vec![LinkProvider::GitHub]
    }

    fn of_agent(&self, agent: &AgentId) -> Option<Self> {
        Some(Self {
            kombi: Some(agent.clone()),
            ..self.clone()
        })
    }

    async fn status(
        &self,
        owner: &UserId,
        provider: LinkProvider,
    ) -> Result<Option<AccountLink>, LinkFlowError> {
        github_only(provider)?;
        Ok(self.app(owner).await?.map(|app| app.link))
    }

    async fn begin(
        &self,
        owner: &UserId,
        provider: LinkProvider,
        redirect_uri: &str,
        now: Timestamp,
    ) -> Result<LinkStart, LinkFlowError> {
        github_only(provider)?;
        if redirect_uri != self.return_url {
            return Err(LinkFlowError::RedirectNotListed);
        }
        let expires_at = now
            .checked_add(FLOW_LASTS)
            .map_err(|_| unavailable("the clock is out of range"))?;
        if let Some(app) = self.app(owner).await? {
            return Ok(LinkStart {
                authorize_url: app.install_url,
                expires_at,
            });
        }
        let person = self.about(json!({ "person": owner.as_str() }));
        let (status, body) = self
            .ask(Method::POST, self.url(&["flows"])?, Some(&person))
            .await?;
        if status != StatusCode::OK {
            return Err(unavailable("the platform did not begin a GitHub App"));
        }
        let (Some(post_url), Some(manifest)) = (
            body.get("postUrl").and_then(web_address),
            body.get("manifest").filter(|m| m.is_object()),
        ) else {
            return Err(unavailable("the platform's answer is not a manifest"));
        };
        let form = json!({ "postUrl": post_url, "manifest": manifest }).to_string();
        let mut page = self.connect_page.clone();
        page.set_fragment(Some(&URL_SAFE_NO_PAD.encode(form)));
        Ok(LinkStart {
            authorize_url: page.into(),
            expires_at,
        })
    }

    async fn complete(
        &self,
        owner: &UserId,
        provider: LinkProvider,
        code: &str,
        state: &str,
        _now: Timestamp,
    ) -> Result<AccountLink, LinkFlowError> {
        github_only(provider)?;
        let sent = self.about(json!({ "person": owner.as_str(), "code": code, "state": state }));
        match self
            .ask(Method::POST, self.url(&["flows", "complete"])?, Some(&sent))
            .await?
        {
            (StatusCode::OK, body) => Ok(app_of(owner, &body)?.link),
            // Unknown, ended or another person's: the platform has one answer for all.
            (StatusCode::BAD_REQUEST, _) => Err(LinkFlowError::UnknownFlow),
            // GitHub refused the code: it was used, or it ended.
            (StatusCode::BAD_GATEWAY, _) => Err(LinkFlowError::AuthorizationRefused),
            (StatusCode::SERVICE_UNAVAILABLE, _) => Err(LinkFlowError::ProviderUnavailable),
            _ => Err(unavailable("the platform refused to finish a GitHub App")),
        }
    }

    /// The platform forgets the App and removes its key. The App itself stays in the person's settings on GitHub,
    /// where only they can delete it, so nothing is ever said to be revoked there.
    async fn unlink(
        &self,
        owner: &UserId,
        provider: LinkProvider,
        _force: bool,
        _now: Timestamp,
    ) -> Result<LinkRemoved, LinkFlowError> {
        github_only(provider)?;
        match self.ask(Method::DELETE, self.url_of(owner)?, None).await? {
            // 404: a platform that keeps no Apps of agents has none to forget.
            (StatusCode::OK | StatusCode::NOT_FOUND, _) => Ok(LinkRemoved {
                revoked_at_provider: false,
            }),
            _ => Err(unavailable("the platform did not forget a GitHub App")),
        }
    }

    async fn lease(
        &self,
        _owner: &UserId,
        _provider: LinkProvider,
        _ttl: SignedDuration,
        _now: Timestamp,
    ) -> Result<TokenLease, LinkFlowError> {
        Err(LinkFlowError::NotConfigured)
    }
}
