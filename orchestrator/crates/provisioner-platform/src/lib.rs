//! [`PlatformProvisioner`]: the [`AgentProvisioner`] over the Platform API's owner routes
//! (`/v1/owners/{owner}/agents/{name}`, permission `platform:agents.own`).
//!
//! The contract is the platform's OpenAPI document,
//! `docs/api/platform-api-v1.openapi.json` in another-agentic-platform. Nothing of the platform's
//! crates is a dependency (ADR 0007): the adapter speaks HTTP and JSON.
//!
//! * A **create** is `PUT` with `If-None-Match: *`: of two first messages at once the platform
//!   makes one agent and answers the other `409` `already-exists`. The other `409`s
//!   (`managed-by-gitops`, `deleting`, `conflict`) are told apart by the problem's `type` and are
//!   not "made".
//! * A **resume** is `PUT` with `If-Match` and `suspend: false`; a `412` re-reads and decides again.
//! * **Ready** is the agent's `state`, polled until [`PlatformConfig::ready_timeout`].
//! * The form of each kind is the deployment's ([`PlatformConfig::with_form`]): the adapter adds
//!   `name`, `owner`, `account` and `suspend` and nothing else, so it holds no model, image or
//!   secret. `account` is the [`AccountId`] the caller passes (the platform's
//!   `AgentService.spec.account`, ADR 0108); it names a person, so it is in the request body and in
//!   no error and no `Debug` of this crate, which logs nothing.
//! * What the orchestrator presents is one of two modes ([`PlatformAuth`]): a bearer token from a
//!   [`PlatformCredentials`], or a **client certificate** on the TLS connection from a
//!   [`PlatformClientCertificates`] (ANR-809). A mode is chosen when the provisioner is built and
//!   never falls back to the other: in certificate mode a certificate that cannot be had sends
//!   nothing, and no `Authorization` header is sent.

mod github_links;
mod oidc;

pub use github_links::PlatformGithubLinks;
pub use oidc::{OidcClientConfig, OidcClientCredentials};

use orch_cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use orch_core::{
    AccountId, AccountMember, BoxError, CloudAgentForm, CloudAgentGithub, CloudAgentId,
    CloudAgentKind, CloudAgentState, StartPhase, UserId,
};
use orch_ports::{
    AgentKind, AgentOwner, AgentProvisioner, AgentStarts, AgentState, BlockedReason, Clock,
    CloudAgentRecord, CloudAgents, CloudAgentsError, PlatformClientCertificate,
    PlatformClientCertificates, PlatformCredentials, PlatformCredentialsError, PlatformToken,
    PlatformTokenFuture, ProvisionError, ProvisionedAgent, SystemClock,
};
use reqwest::header::{AUTHORIZATION, ETAG, HeaderValue, IF_MATCH, IF_NONE_MATCH};
use reqwest::{Method, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroizing;

/// Times a write is tried again after the platform says the agent changed meanwhile.
const MAX_RACES: u32 = 8;

/// What the orchestrator presents to the Platform API. One mode per provisioner, chosen at build
/// time: the two never fall back to one another.
#[derive(Clone)]
pub enum PlatformAuth {
    /// A bearer token, asked of the port before every request and never kept.
    Bearer(Arc<dyn PlatformCredentials>),
    /// A client certificate presented on the TLS connection, asked of the port before every request
    /// (so a renewal is the port's business); no `Authorization` header is sent.
    ClientCertificate(Arc<dyn PlatformClientCertificates>),
}

impl fmt::Debug for PlatformAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlatformAuth::Bearer(_) => f.write_str("PlatformAuth::Bearer(<redacted>)"),
            PlatformAuth::ClientCertificate(_) => {
                f.write_str("PlatformAuth::ClientCertificate(<redacted>)")
            }
        }
    }
}

/// A model a person may pick for a cloud agent, mapped to the platform's endpoint and alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAgentModel {
    /// The id a person's form names (`cloudAgents.models[].id`).
    pub id: String,
    /// The platform's `ModelEndpoint` by name (`model.endpoint` of the platform's form).
    pub endpoint: String,
    /// The alias the endpoint serves (`model.model` of the platform's form).
    pub model: String,
    /// The model's context window in tokens (`model.contextWindow` of the platform's form). `None`: the
    /// deployment's form keeps its own.
    pub context_window: Option<u64>,
}

/// How to reach the Platform API.
#[derive(Clone)]
pub struct PlatformConfig {
    /// The API's base URL (`https://platform.example.com`), `http` or `https`, with a host and no
    /// user name or password. `/v1/...` is appended. A client certificate needs `https`.
    pub url: String,
    /// What the orchestrator presents (it must hold `platform:agents.own`). Asked before every
    /// request, so a token or a certificate that expires or rotates is the port's business.
    pub auth: PlatformAuth,
    /// PEM certificates the listener's certificate is also checked against, besides the system's
    /// roots (a private authority). `None`: the system's roots alone.
    pub server_ca_pem: Option<String>,
    /// The agent form of each kind, without `name`, `owner`, `account` and `suspend`.
    pub forms: HashMap<AgentKind, Value>,
    /// The form of each kind of cloud agent a person may make (ADR 0131), without what the adapter sets. It is
    /// apart from [`forms`](Self::forms): the deployment's own coder and a coder a person makes differ.
    pub cloud_agent_forms: HashMap<CloudAgentKind, Value>,
    /// The models a cloud agent's form may name (ADR 0131), by the id the person's form carries.
    pub cloud_agent_models: Vec<CloudAgentModel>,
    /// How long one request may take.
    pub timeout: Duration,
    /// How long [`ensure_ready`](AgentProvisioner::ensure_ready) waits for `ready`.
    pub ready_timeout: Duration,
    /// How often the state is read while waiting.
    pub poll_interval: Duration,
    /// Whether to honour `HTTP(S)_PROXY` from the environment.
    pub use_system_proxy: bool,
    /// What "now" is for the one thing the provisioner judges itself: a client certificate whose
    /// end of validity has passed is not presented. The system clock; the same one the certificate
    /// source is given in a deployment, and one clock in a test ([`with_clock`](Self::with_clock)).
    pub clock: Arc<dyn Clock>,
}

impl PlatformConfig {
    /// A configuration for `url` with a fixed `token`: no forms, 5 s per request, 120 s to be
    /// ready, polled every 2 s, the environment's proxy honoured.
    pub fn new(url: impl Into<String>, token: SecretString) -> Self {
        Self::with_credentials(url, Arc::new(StaticCredentials::new(token)))
    }

    /// The same, presenting what `credentials` gives at each request.
    pub fn with_credentials(
        url: impl Into<String>,
        credentials: Arc<dyn PlatformCredentials>,
    ) -> Self {
        Self::with_auth(url, PlatformAuth::Bearer(credentials))
    }

    /// The same, presenting the client certificate `certificates` gives at each request, on the
    /// TLS connection and with no `Authorization` header. `url` must be `https`.
    pub fn with_client_certificate(
        url: impl Into<String>,
        certificates: Arc<dyn PlatformClientCertificates>,
    ) -> Self {
        Self::with_auth(url, PlatformAuth::ClientCertificate(certificates))
    }

    fn with_auth(url: impl Into<String>, auth: PlatformAuth) -> Self {
        PlatformConfig {
            url: url.into(),
            auth,
            server_ca_pem: None,
            forms: HashMap::new(),
            cloud_agent_forms: HashMap::new(),
            cloud_agent_models: Vec::new(),
            timeout: Duration::from_secs(5),
            ready_timeout: Duration::from_secs(120),
            poll_interval: Duration::from_secs(2),
            use_system_proxy: true,
            clock: Arc::new(SystemClock),
        }
    }

    /// Sets the form of `kind` (a JSON object).
    #[must_use]
    pub fn with_form(mut self, kind: AgentKind, form: Value) -> Self {
        self.forms.insert(kind, form);
        self
    }

    /// Sets the form of the cloud agents of `kind` (ADR 0131, a JSON object): the deployment's defaults, which
    /// the person's instructions, model, title, description and skills are merged into.
    #[must_use]
    pub fn with_cloud_agent_form(mut self, kind: CloudAgentKind, form: Value) -> Self {
        self.cloud_agent_forms.insert(kind, form);
        self
    }

    /// Sets the models a cloud agent's form may name (ADR 0131).
    #[must_use]
    pub fn with_cloud_agent_models(mut self, models: Vec<CloudAgentModel>) -> Self {
        self.cloud_agent_models = models;
        self
    }

    /// Sets how long to wait for `ready`.
    #[must_use]
    pub fn with_ready_timeout(mut self, timeout: Duration) -> Self {
        self.ready_timeout = timeout;
        self
    }

    /// Sets how often the state is read while waiting.
    #[must_use]
    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    /// Also trusts the PEM certificates in `pem` for the listener (a private authority).
    #[must_use]
    pub fn with_server_ca_pem(mut self, pem: impl Into<String>) -> Self {
        self.server_ca_pem = Some(pem.into());
        self
    }

    /// Judges the end of a client certificate's validity on `clock` (the system clock by default).
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Reaches the API directly, whatever the environment's proxy says.
    #[must_use]
    pub fn without_system_proxy(mut self) -> Self {
        self.use_system_proxy = false;
        self
    }
}

impl fmt::Debug for PlatformConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformConfig")
            .field("url", &self.url)
            .field("auth", &self.auth)
            .field("kinds", &self.forms.keys().collect::<Vec<_>>())
            .field("ready_timeout", &self.ready_timeout)
            .finish_non_exhaustive()
    }
}

/// The provisioner could not be built.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// The URL is not an absolute `http(s)` URL with a host and no user name or password.
    #[error(
        "the platform URL must be an absolute http:// or https:// URL with a host and no user name or password"
    )]
    BadUrl,
    /// A client certificate is presented on a TLS connection, so the URL must be `https`.
    #[error("a client certificate needs an https:// platform URL")]
    CertificateNeedsHttps,
    /// The PEM certificates given for the listener cannot be read.
    #[error("the platform's server CA is not a PEM certificate bundle")]
    BadServerCa,
    /// A form is not a JSON object, or sets a field the adapter owns.
    #[error("the form of {0:?} must be a JSON object without name, owner, account or suspend")]
    BadForm(AgentKind),
    /// The same of the form of a cloud agent.
    #[error(
        "the cloud agent form of {0:?} must be a JSON object without name, owner, account or suspend"
    )]
    BadCloudAgentForm(CloudAgentKind),
    /// The HTTP client could not be built.
    #[error("cannot build the platform HTTP client")]
    Http(#[source] BoxError),
}

/// What every client of the provisioner shares.
struct ClientSettings {
    timeout: Duration,
    use_system_proxy: bool,
    roots: Vec<reqwest::Certificate>,
}

impl ClientSettings {
    /// A client with these settings, presenting `identity` on the TLS connection when there is one.
    fn build(&self, identity: Option<reqwest::Identity>) -> Result<reqwest::Client, BuildError> {
        // Err means a provider is already installed, which is what we want.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut builder = reqwest::Client::builder()
            .timeout(self.timeout)
            .connect_timeout(self.timeout)
            // What is presented goes to the configured URL and nowhere else.
            .redirect(reqwest::redirect::Policy::none());
        if !self.use_system_proxy {
            builder = builder.no_proxy();
        }
        for root in &self.roots {
            builder = builder.add_root_certificate(root.clone());
        }
        if let Some(identity) = identity {
            builder = builder.identity(identity);
        }
        builder
            .build()
            .map_err(|e| BuildError::Http(e.without_url().into()))
    }
}

/// A port's refusal is the platform's refusal; anything else is "try later".
fn credentials_error(e: PlatformCredentialsError) -> ProvisionError {
    match e {
        PlatformCredentialsError::Refused => ProvisionError::Refused,
        other => ProvisionError::unavailable(other),
    }
}

/// The TLS identity of a certificate: its chain and its key, as the one PEM buffer reqwest reads.
/// The buffer holds the key, so it is wiped when it is dropped.
fn identity_of(
    certificate: &PlatformClientCertificate,
) -> Result<reqwest::Identity, ProvisionError> {
    let mut pem = Zeroizing::new(String::new());
    for der in certificate.chain_der() {
        push_pem(&mut pem, "CERTIFICATE", der);
    }
    push_pem(&mut pem, "PRIVATE KEY", certificate.expose_key_pkcs8());
    reqwest::Identity::from_pem(pem.as_bytes())
        .map_err(|_| ProvisionError::unavailable("the platform client certificate is unusable"))
}

fn push_pem(out: &mut String, label: &str, der: &[u8]) {
    let mut body = Zeroizing::new(String::new());
    B64.encode_string(der, &mut body);
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    for line in body.as_bytes().chunks(64) {
        out.extend(line.iter().map(|b| char::from(*b)));
        out.push('\n');
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
}

/// What a read of one agent said.
struct Seen {
    state: AgentState,
    /// `spec.suspend`, as stored. A sleeping agent is `Suspended` with `false` here; one that was
    /// stopped has `true`, and the platform never wakes it.
    suspend: bool,
    /// The runtime names a fault that a new form can mend, such as an image that cannot be pulled.
    broken: bool,
    /// For a `Blocked` agent: the reason of a condition that waiting cannot clear, if there is one.
    terminal: Option<BlockedReason>,
    /// What it waits for while it starts.
    start: Option<StartPhase>,
    etag: Option<HeaderValue>,
}

/// A token that never changes: for a deployment that hands the orchestrator one, and for tests.
pub struct StaticCredentials(SecretString);

impl StaticCredentials {
    /// Presents `token` at every request.
    pub fn new(token: SecretString) -> Self {
        Self(token)
    }
}

impl fmt::Debug for StaticCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StaticCredentials(<redacted>)")
    }
}

impl PlatformCredentials for StaticCredentials {
    fn token(&self) -> PlatformTokenFuture<'_> {
        let token = PlatformToken::new(self.0.expose_secret());
        Box::pin(async move { Ok(token) })
    }
}

/// The [`AgentProvisioner`] over the Platform API.
#[derive(Clone)]
pub struct PlatformProvisioner {
    /// The client of the bearer mode (and a plain one, never used, in the certificate mode).
    http: reqwest::Client,
    /// How the clients are built, for the certificate mode which builds one per certificate.
    settings: Arc<ClientSettings>,
    /// The certificate mode's client and the serial of the certificate it presents: rebuilt exactly
    /// when the serial changes.
    mtls: Arc<Cell<Option<(String, reqwest::Client)>>>,
    base: Url,
    auth: PlatformAuth,
    clock: Arc<dyn Clock>,
    forms: HashMap<AgentKind, Value>,
    cloud_agent_forms: HashMap<CloudAgentKind, Value>,
    cloud_agent_models: Vec<CloudAgentModel>,
    ready_timeout: Duration,
    poll_interval: Duration,
}

impl fmt::Debug for PlatformProvisioner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformProvisioner")
            .field("base", &self.base.as_str())
            .finish_non_exhaustive()
    }
}

impl PlatformProvisioner {
    /// Builds the provisioner, checking the URL, the token and the forms.
    pub fn new(cfg: PlatformConfig) -> Result<Self, BuildError> {
        let base = Url::parse(cfg.url.trim()).map_err(|_| BuildError::BadUrl)?;
        let ok = matches!(base.scheme(), "http" | "https")
            && base.host_str().is_some()
            && base.username().is_empty()
            && base.password().is_none();
        if !ok {
            return Err(BuildError::BadUrl);
        }
        let bad = |form: &Value| {
            form.as_object().is_none_or(|object| {
                ["name", "owner", "account", "suspend"]
                    .iter()
                    .any(|k| object.contains_key(*k))
            })
        };
        if let Some((kind, _)) = cfg.forms.iter().find(|(_, form)| bad(form)) {
            return Err(BuildError::BadForm(*kind));
        }
        if let Some((kind, _)) = cfg.cloud_agent_forms.iter().find(|(_, form)| bad(form)) {
            return Err(BuildError::BadCloudAgentForm(*kind));
        }
        let mut roots = Vec::new();
        if let Some(pem) = &cfg.server_ca_pem {
            roots = reqwest::Certificate::from_pem_bundle(pem.as_bytes())
                .map_err(|_| BuildError::BadServerCa)?;
            if roots.is_empty() {
                return Err(BuildError::BadServerCa);
            }
        }
        if matches!(cfg.auth, PlatformAuth::ClientCertificate(_)) && base.scheme() != "https" {
            return Err(BuildError::CertificateNeedsHttps);
        }
        let settings = Arc::new(ClientSettings {
            timeout: cfg.timeout,
            use_system_proxy: cfg.use_system_proxy,
            roots,
        });
        let http = settings.build(None)?;
        Ok(PlatformProvisioner {
            http,
            settings,
            mtls: Arc::new(Cell::new(None)),
            base,
            auth: cfg.auth,
            clock: cfg.clock,
            forms: cfg.forms,
            cloud_agent_forms: cfg.cloud_agent_forms,
            cloud_agent_models: cfg.cloud_agent_models,
            ready_timeout: cfg.ready_timeout,
            poll_interval: cfg.poll_interval,
        })
    }

    fn url(&self, owner: &AgentOwner, name: &str) -> Result<Url, ProvisionError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| ProvisionError::Invalid)?
            .pop_if_empty()
            .extend(["v1", "owners", owner.as_str(), "agents", name]);
        Ok(url)
    }

    fn form(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
        name: &str,
        account: &AccountId,
        suspend: bool,
    ) -> Result<Value, ProvisionError> {
        let mut form = self
            .forms
            .get(&kind)
            .cloned()
            .ok_or(ProvisionError::Invalid)?;
        if let Some(object) = form.as_object_mut() {
            object.insert("name".into(), json!(name));
            object.insert("owner".into(), json!(owner.as_str()));
            object.insert("account".into(), json!(account.as_str()));
            object.insert("suspend".into(), json!(suspend));
        }
        Ok(form)
    }

    /// The client to send with and, in the bearer mode, the `Authorization` header.
    async fn identity(&self) -> Result<(reqwest::Client, Option<HeaderValue>), ProvisionError> {
        match &self.auth {
            PlatformAuth::Bearer(credentials) => {
                let token = credentials.token().await.map_err(credentials_error)?;
                let mut authorization =
                    HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                        .map_err(|_| ProvisionError::Refused)?;
                authorization.set_sensitive(true);
                Ok((self.http.clone(), Some(authorization)))
            }
            PlatformAuth::ClientCertificate(certificates) => {
                let certificate = certificates.current().await.map_err(credentials_error)?;
                // The port answers a certificate that is valid now; the platform would refuse one
                // that is not, but it is not the only check: nothing is sent with a lapsed one.
                if certificate.not_after() <= self.clock.now() {
                    return Err(ProvisionError::unavailable(
                        "the platform client certificate is over",
                    ));
                }
                Ok((self.certificate_client(&certificate)?, None))
            }
        }
    }

    /// The client that presents `certificate`: the cached one while the serial is the same, a new
    /// one (a new connection pool, so a new TLS handshake with the new identity) when it changed.
    fn certificate_client(
        &self,
        certificate: &PlatformClientCertificate,
    ) -> Result<reqwest::Client, ProvisionError> {
        self.mtls.with(|cache| {
            if let Some((_, client)) = cache
                .as_ref()
                .filter(|(serial, _)| serial.as_str() == certificate.serial())
            {
                return Ok(client.clone());
            }
            let identity = identity_of(certificate)?;
            let client = self
                .settings
                .build(Some(identity))
                .map_err(ProvisionError::unavailable)?;
            *cache = Some((certificate.serial().to_owned(), client.clone()));
            Ok(client)
        })
    }

    async fn send(
        &self,
        method: Method,
        url: Url,
        headers: &[(reqwest::header::HeaderName, HeaderValue)],
        body: Option<&Value>,
    ) -> Result<reqwest::Response, ProvisionError> {
        // Asked at every request, and never kept: the port owns expiry and rotation. In the
        // certificate mode an error ends here: nothing is sent without an identity.
        let (client, authorization) = self.identity().await?;
        let mut request = client.request(method, url);
        if let Some(authorization) = authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        for (name, value) in headers {
            request = request.header(name, value.clone());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        request
            .send()
            .await
            .map_err(|e| ProvisionError::unavailable(e.without_url()))
    }

    /// Maps a status that is none of the ones the caller expects.
    fn unexpected(status: StatusCode) -> ProvisionError {
        match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProvisionError::Refused,
            StatusCode::BAD_REQUEST
            | StatusCode::UNPROCESSABLE_ENTITY
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::UNSUPPORTED_MEDIA_TYPE => ProvisionError::Invalid,
            other => ProvisionError::unavailable(format!("the platform answered {other}")),
        }
    }

    async fn get(&self, owner: &AgentOwner, name: &str) -> Result<Option<Seen>, ProvisionError> {
        let response = self
            .send(Method::GET, self.url(owner, name)?, &[], None)
            .await?;
        match response.status() {
            StatusCode::OK => {
                let etag = response.headers().get(ETAG).cloned();
                let body: Value = response
                    .json()
                    .await
                    .map_err(|e| ProvisionError::unavailable(e.without_url()))?;
                let state = parse_state(body.get("state").and_then(Value::as_str))?;
                let terminal = if state == AgentState::Blocked {
                    terminal_reason(&body)
                } else {
                    None
                };
                let suspend = body
                    .get("suspend")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                Ok(Some(Seen {
                    state,
                    suspend,
                    broken: broken(&body),
                    start: start_phase(&body),
                    terminal,
                    etag,
                }))
            }
            StatusCode::NOT_FOUND => Ok(None),
            other => Err(Self::unexpected(other)),
        }
    }

    /// Creates the agent. `true`: made or already there; `false` never (an error says why).
    async fn create(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
        name: &str,
        account: &AccountId,
    ) -> Result<(), ProvisionError> {
        let form = self.form(owner, kind, name, account, false)?;
        let response = self
            .send(
                Method::PUT,
                self.url(owner, name)?,
                &[(IF_NONE_MATCH, HeaderValue::from_static("*"))],
                Some(&form),
            )
            .await?;
        match response.status() {
            StatusCode::CREATED | StatusCode::OK => Ok(()),
            // Only `already-exists` means somebody made it first, which is what we wanted. The
            // platform's other 409s are different facts and must not read as "made".
            StatusCode::CONFLICT => match problem_slug(response).await.as_deref() {
                Some("already-exists") => Ok(()),
                // An agent managed by GitOps is not ours to write: retrying cannot help.
                Some("managed-by-gitops") => Err(ProvisionError::Invalid),
                Some("deleting") => Err(ProvisionError::Deleting),
                // `conflict`, a slug this build does not know, or no readable problem.
                _ => Err(ProvisionError::unavailable(
                    "the platform answered 409 for a reason this build cannot treat as made",
                )),
            },
            other => Err(Self::unexpected(other)),
        }
    }

    /// Replaces the agent with the owner's form, their account and `suspend`. `false`: the agent
    /// changed or went away, read again.
    async fn replace(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
        name: &str,
        etag: &HeaderValue,
        account: &AccountId,
        suspend: bool,
    ) -> Result<bool, ProvisionError> {
        let form = self.form(owner, kind, name, account, suspend)?;
        let response = self
            .send(
                Method::PUT,
                self.url(owner, name)?,
                &[(IF_MATCH, etag.clone())],
                Some(&form),
            )
            .await?;
        match response.status() {
            StatusCode::OK | StatusCode::CREATED => Ok(true),
            StatusCode::PRECONDITION_FAILED | StatusCode::NOT_FOUND | StatusCode::CONFLICT => {
                Ok(false)
            }
            other => Err(Self::unexpected(other)),
        }
    }
}

/// The slug of a problem answer (`urn:vymalo:agents:problem:<slug>`), if the body is one.
async fn problem_slug(response: reqwest::Response) -> Option<String> {
    let body: Value = response.json().await.ok()?;
    let kind = body.get("type")?.as_str()?;
    kind.strip_prefix("urn:vymalo:agents:problem:")
        .map(str::to_owned)
}

/// The conditions of a `Blocked` agent that waiting cannot clear, as the platform writes them
/// (`conditions` of the agent's detail: objects with `type`, `status` and `reason`; the platform's
/// `crates/api/src/status.rs` names the reasons): a `RuntimeReady` that is `False` for `NameConflict`
/// (an object the runtime needs exists and is not the platform's) and a `StoreReady` that is
/// `False` for `CNPGNotInstalled` (the database operator is absent). Every other blocked reason
/// (`ClusterNotReady`, `ConfigNotResolved`, `ConfigInvalid`, which also covers a referent not made
/// yet) passes by itself and is waited for; a missing or unreadable `conditions` is waited for too.
fn terminal_reason(body: &Value) -> Option<BlockedReason> {
    body.get("conditions")?.as_array()?.iter().find_map(|c| {
        let field = |name: &str| c.get(name).and_then(Value::as_str);
        if field("status") != Some("False") {
            return None;
        }
        match (field("type")?, field("reason")?) {
            ("RuntimeReady", "NameConflict") => Some(BlockedReason::NameConflict),
            ("StoreReady", "CNPGNotInstalled") => Some(BlockedReason::StoreOperatorMissing),
            _ => None,
        }
    })
}

/// Whether the runtime says why the agent cannot run (`RuntimeReady` is `False` for one of the platform's
/// issues). A rollout and a wake are `False` too, with a reason of their own, and pass by themselves.
fn broken(body: &Value) -> bool {
    let conditions = body.get("conditions").and_then(Value::as_array);
    conditions.into_iter().flatten().any(|c| {
        let field = |name: &str| c.get(name).and_then(Value::as_str);
        field("type") == Some("RuntimeReady")
            && field("status") == Some("False")
            && matches!(
                field("reason"),
                Some("ImagePull" | "CrashLoop" | "ConfigRejected" | "MissingSecret")
            )
    })
}

fn parse_state(text: Option<&str>) -> Result<AgentState, ProvisionError> {
    Ok(match text {
        Some("saving") => AgentState::Saving,
        Some("blocked") => AgentState::Blocked,
        Some("degraded") => AgentState::Degraded,
        Some("ready") => AgentState::Ready,
        Some("suspended") => AgentState::Suspended,
        Some("deleting") => AgentState::Deleting,
        _ => {
            return Err(ProvisionError::unavailable(
                "an agent state this build cannot read",
            ));
        }
    })
}

fn raced() -> ProvisionError {
    ProvisionError::unavailable("the agent kept changing while it was being read")
}

impl AgentProvisioner for PlatformProvisioner {
    async fn ensure_ready(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
        account: &AccountId,
    ) -> Result<ProvisionedAgent, ProvisionError> {
        let name = kind.agent_name(owner);
        let deadline = Instant::now() + self.ready_timeout;
        let mut races = 0;
        let mut last = AgentState::Saving;
        loop {
            match self.get(owner, &name).await? {
                None => {
                    races += 1;
                    if races > MAX_RACES {
                        // Made, and still not ours to read: the name is held by another owner.
                        return Err(ProvisionError::Invalid);
                    }
                    self.create(owner, kind, &name, account).await?;
                }
                Some(seen) => {
                    last = seen.state;
                    // Blocked is waited for like Saving, because a fresh store or a referent not
                    // made yet blocks an agent that then goes `ready`; only a reason that waiting
                    // cannot clear (`terminal_reason`) ends the wait at once.
                    if let Some(reason) = seen.terminal {
                        return Err(ProvisionError::Blocked { reason });
                    }
                    match seen.state {
                        AgentState::Ready => {
                            return Ok(ProvisionedAgent {
                                name,
                                state: AgentState::Ready,
                            });
                        }
                        AgentState::Deleting => return Err(ProvisionError::Deleting),
                        AgentState::Suspended => {
                            races += 1;
                            if races > MAX_RACES {
                                return Err(raced());
                            }
                            let etag = seen.etag.ok_or_else(raced)?;
                            self.replace(owner, kind, &name, &etag, account, false)
                                .await?;
                        }
                        // Saving and Degraded (applied, not ready: a rollout or a crash loop that
                        // goes back to Ready by itself) are waited for, up to the bound.
                        AgentState::Saving | AgentState::Blocked | AgentState::Degraded => {
                            if Instant::now() >= deadline {
                                return Err(ProvisionError::NotReady { last });
                            }
                            tokio::time::sleep(self.poll_interval).await;
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(ProvisionError::NotReady { last });
            }
        }
    }

    async fn state(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
    ) -> Result<Option<AgentState>, ProvisionError> {
        Ok(self
            .get(owner, &kind.agent_name(owner))
            .await?
            .map(|s| s.state))
    }

    async fn suspend(
        &self,
        owner: &AgentOwner,
        kind: AgentKind,
        account: &AccountId,
    ) -> Result<(), ProvisionError> {
        let name = kind.agent_name(owner);
        for _ in 0..MAX_RACES {
            let Some(seen) = self.get(owner, &name).await? else {
                return Ok(());
            };
            if matches!(seen.state, AgentState::Suspended | AgentState::Deleting) {
                return Ok(());
            }
            let etag = seen.etag.ok_or_else(raced)?;
            if self
                .replace(owner, kind, &name, &etag, account, true)
                .await?
            {
                return Ok(());
            }
        }
        Err(raced())
    }

    async fn delete(&self, owner: &AgentOwner, kind: AgentKind) -> Result<(), ProvisionError> {
        let name = kind.agent_name(owner);
        for _ in 0..MAX_RACES {
            let Some(seen) = self.get(owner, &name).await? else {
                return Ok(());
            };
            let etag = seen.etag.ok_or_else(raced)?;
            let response = self
                .send(
                    Method::DELETE,
                    self.url(owner, &name)?,
                    &[(IF_MATCH, etag)],
                    None,
                )
                .await?;
            match response.status() {
                StatusCode::OK
                | StatusCode::ACCEPTED
                | StatusCode::NO_CONTENT
                | StatusCode::NOT_FOUND => return Ok(()),
                StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {}
                other => return Err(Self::unexpected(other)),
            }
        }
        Err(raced())
    }
}

/// The registry tag that keeps one of a cloud agent's tool servers: `tool-<id>`. The tool servers
/// are the orchestrator's (ADR 0024), not the platform's, so the platform form carries them only as
/// tags, which a list reads back.
const TOOL_TAG: &str = "tool-";

/// The platform's refusal of a call, as the port says it.
fn cloud_error(e: ProvisionError) -> CloudAgentsError {
    match e {
        ProvisionError::Refused => CloudAgentsError::Refused,
        ProvisionError::Invalid => CloudAgentsError::Invalid,
        ProvisionError::Unavailable { source } => CloudAgentsError::Unavailable { source },
        // The other errors are those of waiting for readiness, which a cloud agent call never does.
        other => CloudAgentsError::unavailable(other),
    }
}

/// Writes what the person lets the agent do on GitHub over what the deployment's form says. A deployment that gives the kind
/// no GitHub gives none here either, whatever the person's form asks.
fn github_of(agent: &mut serde_json::Map<String, Value>, form: &CloudAgentForm) {
    let Some(level) = form.github else {
        return;
    };
    match form.kind {
        CloudAgentKind::Folder => {
            if !agent.contains_key("githubAccess") {
                return;
            }
            if level == CloudAgentGithub::Off {
                agent.remove("githubAccess");
            } else {
                agent.insert("githubAccess".into(), json!(level.as_str()));
            }
        }
        CloudAgentKind::Coder => {
            if level == CloudAgentGithub::Off {
                agent.insert("githubAccount".into(), json!("none"));
            }
        }
    }
}

/// An agent made in an account of several members works on GitHub for everyone it is shared with there; a person's own agent for
/// that person alone, the platform's default, so nothing is written for it. A coder takes the work of whoever may write to it.
fn github_callers_of(agent: &mut serde_json::Map<String, Value>, account: &AccountId) {
    if agent.contains_key("githubAccess") && AccountMember::is_key(&UserId::new(account.as_str())) {
        agent.insert("githubCallers".into(), json!("everyone"));
    }
}

/// Writes how long the person lets the agent keep a chat's files over what the deployment's form says. A deployment that
/// keeps none for the kind keeps none here either.
fn files_of(agent: &mut serde_json::Map<String, Value>, form: &CloudAgentForm) {
    let Some(kept) = agent.get_mut("keepFiles") else {
        return;
    };
    if form.one_chat == Some(true) {
        *kept = json!("always");
    } else if let Some(days) = form.keep_files_days {
        *kept = json!(format!("{days}d"));
    }
}

/// The slug of a problem body (`urn:vymalo:agents:problem:<slug>`).
fn slug_of(body: &Value) -> Option<&str> {
    body.get("type")?
        .as_str()?
        .strip_prefix("urn:vymalo:agents:problem:")
}

impl PlatformProvisioner {
    /// The platform's form of the cloud agent `id`: the deployment's form of its kind with the person's
    /// parts merged in. The audience is never set (administrators only in the platform's registry):
    /// a person's own agents are listed to them through the orchestrator alone.
    fn cloud_agent_form(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<Value, CloudAgentsError> {
        if id.owner() != owner.as_str() {
            return Err(CloudAgentsError::Invalid);
        }
        let model = self
            .cloud_agent_models
            .iter()
            .find(|m| m.id == form.model)
            .ok_or(CloudAgentsError::Invalid)?;
        let mut body = self
            .cloud_agent_forms
            .get(&form.kind)
            .cloned()
            .ok_or(CloudAgentsError::Invalid)?;
        let object = body.as_object_mut().ok_or(CloudAgentsError::Invalid)?;
        object.remove("audience");
        object.insert("name".into(), json!(id.as_str()));
        object.insert("owner".into(), json!(owner.as_str()));
        object.insert("account".into(), json!(account.as_str()));
        object.insert("suspend".into(), json!(false));
        object.insert("title".into(), json!(form.title));
        object.insert("description".into(), json!(form.description));
        object.insert(
            "tags".into(),
            json!(
                form.tool_servers
                    .iter()
                    .map(|t| format!("{TOOL_TAG}{t}"))
                    .collect::<Vec<_>>()
            ),
        );
        // Merge, never replace: the deployment's form may set more of `model` (such as `auth:
        // injector`, which the platform requires of a keyless endpoint). Only the person's choice
        // of endpoint and alias is written over it, with that model's own window when it names one.
        let configured = object
            .entry("model")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(CloudAgentsError::Invalid)?;
        configured.insert("endpoint".into(), json!(model.endpoint));
        configured.insert("model".into(), json!(model.model));
        if let Some(window) = model.context_window {
            configured.insert("contextWindow".into(), json!(window));
        }
        let agent = object
            .entry("agent")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(CloudAgentsError::Invalid)?;
        agent.insert("kind".into(), json!(form.kind.as_str()));
        github_of(agent, form);
        github_callers_of(agent, account);
        files_of(agent, form);
        let files = agent
            .entry("files")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or(CloudAgentsError::Invalid)?;
        files.insert("instructions.md".into(), json!(form.instructions_md(id)));
        // The person's skills (ADR 0131, amendment 14): `skills/<name>/SKILL.md` and the skill's own
        // files. A skill is text and sets no tag, no tool and no setting. The adapter asks again whether
        // each is plain, so a form that skipped the core's check writes nothing outside its folder, and
        // a skill never replaces a file the deployment's form already holds.
        for skill in &form.skills {
            if !skill.is_writable() {
                return Err(CloudAgentsError::Invalid);
            }
            let mut put = |path: String, text: &str| {
                if files.contains_key(&path) {
                    return Err(CloudAgentsError::Invalid);
                }
                files.insert(path, json!(text));
                Ok(())
            };
            put(skill.path(), &skill.skill_md())?;
            for (file, text) in &skill.files {
                put(skill.file_path(file), text)?;
            }
        }
        Ok(body)
    }

    /// The record of one row of the owner's list, or `None` for an agent that is not a cloud agent
    /// of this owner (the owner's coder, for one).
    fn cloud_agent_record(
        owner: &AgentOwner,
        row: &Value,
    ) -> Result<Option<CloudAgentRecord>, CloudAgentsError> {
        let Some(id) = row
            .get("name")
            .and_then(Value::as_str)
            .and_then(|n| CloudAgentId::parse(n).ok())
            .filter(|id| id.owner() == owner.as_str())
        else {
            return Ok(None);
        };
        let Some(kind) = row
            .get("kind")
            .and_then(Value::as_str)
            .and_then(CloudAgentKind::parse)
        else {
            return Ok(None);
        };
        let state =
            match parse_state(row.get("state").and_then(Value::as_str)).map_err(cloud_error)? {
                AgentState::Saving => CloudAgentState::Starting,
                // A blocked agent is waited for like a saving one, unless its reason will not pass.
                AgentState::Blocked => {
                    if terminal_reason(row).is_some() {
                        CloudAgentState::Failed
                    } else {
                        CloudAgentState::Starting
                    }
                }
                AgentState::Degraded if start_phase(row).is_some() => CloudAgentState::Starting,
                AgentState::Ready | AgentState::Degraded => CloudAgentState::Ready,
                AgentState::Suspended => CloudAgentState::Sleeping,
                AgentState::Deleting => CloudAgentState::Deleting,
            };
        let text = |key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let tool_servers = row
            .get("tags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|t| t.strip_prefix(TOOL_TAG))
            .map(str::to_owned)
            .collect();
        Ok(Some(CloudAgentRecord {
            id,
            kind,
            title: text("title"),
            description: text("description"),
            tool_servers,
            state,
        }))
    }
}

impl PlatformProvisioner {
    /// Replaces the owner's cloud agent `id` with the form `form` (ADR 0131, decision 11): the
    /// platform's `PUT` is create-or-replace, so this reads the agent for its `ETag` and writes the
    /// same merged folder form with `If-Match`. The id, and so the name, never changes; a sleeping
    /// agent stays asleep. Another owner's id is `NotFound` without a request, and the platform
    /// answers `404` for it anyway.
    ///
    /// The `CloudAgents` trait's `update` is a call to this.
    ///
    /// # Errors
    /// [`CloudAgentsError::NotFound`], [`CloudAgentsError::Invalid`] for a form the deployment does
    /// not offer, and the platform's failures.
    pub async fn update(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<CloudAgentRecord, CloudAgentsError> {
        self.write_cloud_agent(owner, account, id, form, Write::Save)
            .await?;
        Ok(CloudAgentRecord::starting(id.clone(), form))
    }

    /// The `PUT` of a save and of a refresh. `false`: a refresh found the agent in use and wrote nothing.
    async fn write_cloud_agent(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
        write: Write,
    ) -> Result<bool, CloudAgentsError> {
        if id.owner() != owner.as_str() {
            return Err(CloudAgentsError::NotFound);
        }
        let mut body = self.cloud_agent_form(owner, account, id, form)?;
        for _ in 0..MAX_RACES {
            let Some(seen) = self.get(owner, id.as_str()).await.map_err(cloud_error)? else {
                return Err(CloudAgentsError::NotFound);
            };
            if seen.state == AgentState::Deleting {
                return Err(CloudAgentsError::NotFound);
            }
            let lift_stop = match write {
                Write::Save => false,
                Write::Refresh { lift_stop } => {
                    let unused = matches!(seen.state, AgentState::Suspended | AgentState::Blocked)
                        || (seen.state == AgentState::Degraded && seen.broken);
                    if !unused {
                        return Ok(false);
                    }
                    lift_stop
                }
            };
            let etag = seen.etag.ok_or_else(|| cloud_error(raced()))?;
            if let Some(object) = body.as_object_mut() {
                // The stored flag and never the state: a sleeping agent is `Suspended` too, and
                // `true` would stop it for good.
                object.insert("suspend".into(), json!(seen.suspend && !lift_stop));
            }
            let response = self
                .send(
                    Method::PUT,
                    self.url(owner, id.as_str()).map_err(cloud_error)?,
                    &[(IF_MATCH, etag)],
                    Some(&body),
                )
                .await
                .map_err(cloud_error)?;
            match response.status() {
                StatusCode::OK | StatusCode::CREATED => return Ok(true),
                StatusCode::NOT_FOUND => return Err(CloudAgentsError::NotFound),
                StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {}
                other => return Err(cloud_error(Self::unexpected(other))),
            }
        }
        Err(cloud_error(raced()))
    }
}

/// Who writes a cloud agent again.
#[derive(Clone, Copy)]
enum Write {
    /// A person's save: at once, whatever the agent does.
    Save,
    /// The deployment changed: only an agent nobody uses.
    Refresh { lift_stop: bool },
}

/// What an agent that is starting waits for, from its row: the platform's `startStep`, else (a platform that does not
/// say it) that it sleeps or wakes, from the reason of `RuntimeReady`. An agent its person stopped waits for nothing.
fn start_phase(row: &Value) -> Option<StartPhase> {
    match row.get("startStep").and_then(Value::as_str) {
        Some("machine") => return Some(StartPhase::Machine),
        Some("agent") => return Some(StartPhase::Agent),
        _ => {}
    }
    let conditions = row.get("conditions").and_then(Value::as_array);
    conditions
        .into_iter()
        .flatten()
        .any(|c| {
            let field = |name: &str| c.get(name).and_then(Value::as_str);
            field("type") == Some("RuntimeReady")
                && field("status") == Some("False")
                && matches!(
                    field("reason"),
                    Some("Sleeping" | "Waking" | "WakeTimedOut")
                )
        })
        .then_some(StartPhase::Waking)
}

impl AgentStarts for PlatformProvisioner {
    async fn start_of(&self, id: &CloudAgentId) -> Result<Option<StartPhase>, CloudAgentsError> {
        let Ok(owner) = AgentOwner::new(id.owner().to_owned()) else {
            return Ok(None);
        };
        let seen = self.get(&owner, id.as_str()).await.map_err(cloud_error)?;
        Ok(seen.and_then(|seen| seen.start))
    }
}

impl CloudAgents for PlatformProvisioner {
    async fn update(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<CloudAgentRecord, CloudAgentsError> {
        // the inherent method of the same name and shape
        PlatformProvisioner::update(self, owner, account, id, form).await
    }

    fn digest(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<String, CloudAgentsError> {
        let mut body = self.cloud_agent_form(owner, account, id, form)?;
        // Digests are stored and compared, so they must not depend on the order in which this build keeps the fields (a feature of
        // `serde_json` that any crate of the build can switch on).
        body.sort_all_objects();
        let bytes = serde_json::to_vec(&body).map_err(|_| CloudAgentsError::Invalid)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    async fn refresh(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
        lift_stop: bool,
    ) -> Result<bool, CloudAgentsError> {
        self.write_cloud_agent(owner, account, id, form, Write::Refresh { lift_stop })
            .await
    }

    async fn create(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
        limit: Option<u32>,
    ) -> Result<CloudAgentRecord, CloudAgentsError> {
        let body = self.cloud_agent_form(owner, account, id, form)?;
        let mut headers = vec![(IF_NONE_MATCH, HeaderValue::from_static("*"))];
        if let Some(limit) = limit {
            headers.push((
                reqwest::header::HeaderName::from_static("owner-agent-limit"),
                HeaderValue::from(limit),
            ));
        }
        let response = self
            .send(
                Method::PUT,
                self.url(owner, id.as_str()).map_err(cloud_error)?,
                &headers,
                Some(&body),
            )
            .await
            .map_err(cloud_error)?;
        match response.status() {
            StatusCode::CREATED | StatusCode::OK => {
                Ok(CloudAgentRecord::starting(id.clone(), form))
            }
            StatusCode::CONFLICT => {
                let problem: Value = response.json().await.unwrap_or(Value::Null);
                match slug_of(&problem) {
                    Some("owner-limit") => {
                        let number = |key: &str| {
                            problem
                                .get(key)
                                .and_then(Value::as_u64)
                                .and_then(|n| u32::try_from(n).ok())
                        };
                        // The platform counted: its numbers are the ones to show. Unreadable ones
                        // fall back on the limit that was sent.
                        let limit = number("limit").or(limit).unwrap_or(0);
                        Err(CloudAgentsError::Limit {
                            limit,
                            in_use: number("agentCount").unwrap_or(limit),
                        })
                    }
                    Some("already-exists") => Err(CloudAgentsError::Exists),
                    // An agent managed by GitOps is not ours to write: retrying cannot help.
                    Some("managed-by-gitops") => Err(CloudAgentsError::Invalid),
                    _ => Err(CloudAgentsError::unavailable(
                        "the platform answered 409 for a reason this build cannot treat as made",
                    )),
                }
            }
            other => Err(cloud_error(Self::unexpected(other))),
        }
    }

    async fn list(&self, owner: &AgentOwner) -> Result<Vec<CloudAgentRecord>, CloudAgentsError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| CloudAgentsError::Invalid)?
            .pop_if_empty()
            .extend(["v1", "owners", owner.as_str(), "agents"]);
        let response = self
            .send(Method::GET, url, &[], None)
            .await
            .map_err(cloud_error)?;
        if response.status() != StatusCode::OK {
            return Err(cloud_error(Self::unexpected(response.status())));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|e| CloudAgentsError::unavailable(e.without_url()))?;
        let rows = body
            .get("agents")
            .and_then(Value::as_array)
            .ok_or_else(|| CloudAgentsError::unavailable("a list this build cannot read"))?;
        let mut records = Vec::new();
        for row in rows {
            records.extend(Self::cloud_agent_record(owner, row)?);
        }
        Ok(records)
    }

    async fn delete(&self, owner: &AgentOwner, id: &CloudAgentId) -> Result<(), CloudAgentsError> {
        // The id carries its owner: another owner's id is nobody's here, and nothing is asked.
        if id.owner() != owner.as_str() {
            return Err(CloudAgentsError::NotFound);
        }
        for _ in 0..MAX_RACES {
            let Some(seen) = self.get(owner, id.as_str()).await.map_err(cloud_error)? else {
                return Err(CloudAgentsError::NotFound);
            };
            if seen.state == AgentState::Deleting {
                return Ok(());
            }
            let etag = seen.etag.ok_or_else(|| cloud_error(raced()))?;
            let response = self
                .send(
                    Method::DELETE,
                    self.url(owner, id.as_str()).map_err(cloud_error)?,
                    &[(IF_MATCH, etag)],
                    None,
                )
                .await
                .map_err(cloud_error)?;
            match response.status() {
                StatusCode::OK | StatusCode::ACCEPTED | StatusCode::NO_CONTENT => return Ok(()),
                StatusCode::NOT_FOUND => return Err(CloudAgentsError::NotFound),
                StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT => {}
                other => return Err(cloud_error(Self::unexpected(other))),
            }
        }
        Err(cloud_error(raced()))
    }
}

/// The platform's registry of GitHub Apps (ADR 0131 decision 8, ADR 0136), over `GET /v1/github-apps/by-hook/{hook}`:
/// read only, with the same identity as every other call. The answer is the platform's `AppRecord`: ids, a slug,
/// the person, the scope and the path of the App's secrets. It holds no secret.
impl orch_ports::GithubAppDirectory for PlatformProvisioner {
    fn find_by_hook<'a>(
        &'a self,
        hook: &'a str,
    ) -> futures::future::BoxFuture<
        'a,
        Result<Option<orch_ports::GithubAppRecord>, orch_ports::GithubAppsError>,
    > {
        use orch_ports::{GithubAppRecord, GithubAppsError};
        let failed = |what: &str| GithubAppsError(format!("the platform's App registry: {what}"));
        Box::pin(async move {
            // A hook is what the route's path allows: nothing else is put in a URL.
            let ok = !hook.is_empty()
                && hook.len() <= 64
                && hook
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !ok {
                return Ok(None);
            }
            let mut url = self.base.clone();
            url.path_segments_mut()
                .map_err(|()| failed("the platform URL cannot take a path"))?
                .pop_if_empty()
                .extend(["v1", "github-apps", "by-hook", hook]);
            let response = self
                .send(Method::GET, url, &[], None)
                .await
                .map_err(|_| failed("it did not answer"))?;
            match response.status() {
                StatusCode::OK => {
                    let body: Value = response
                        .json()
                        .await
                        .map_err(|_| failed("the answer is not JSON"))?;
                    let text = |k: &str| body.get(k).and_then(Value::as_str);
                    let (Some(hook), Some(app_id), Some(person), Some(slug), Some(path)) = (
                        text("hook"),
                        body.get("appId").and_then(Value::as_u64),
                        text("person"),
                        text("slug"),
                        text("secretPath"),
                    ) else {
                        return Err(failed("the answer is not an App record"));
                    };
                    let kombi = match body.pointer("/scope/kind").and_then(Value::as_str) {
                        Some("person") => None,
                        Some("kombi") => Some(
                            body.pointer("/scope/kombi")
                                .and_then(Value::as_str)
                                .ok_or_else(|| failed("a Kombi's App names no Kombi"))?
                                .to_owned(),
                        ),
                        _ => return Err(failed("the scope is neither a person's nor a Kombi's")),
                    };
                    Ok(Some(GithubAppRecord {
                        hook: hook.to_owned(),
                        app_id,
                        person: person.to_owned(),
                        kombi,
                        slug: slug.to_owned(),
                        secret_path: path.to_owned(),
                    }))
                }
                StatusCode::NOT_FOUND => Ok(None),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    Err(failed("it refused the orchestrator"))
                }
                _ => Err(failed("it answered a failure")),
            }
        })
    }
}
