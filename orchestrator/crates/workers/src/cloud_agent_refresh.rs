//! Writes a changed deployment to the cloud agents made before it: a pass every
//! [`CloudAgentRefreshConfig::interval`]. What a pass does is the application's
//! ([`CloudAgentRefresher::refresh`]); this is the loop and its timing.
//!
//! **The first pass waits a whole interval**: while a deployment rolls out, the process it replaces still runs
//! with the old settings, and the two would write each other's agents back.
//!
//! It runs wherever the dispatcher runs (the `worker` and `all` roles).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

/// What the loop needs of the application.
#[async_trait]
pub trait CloudAgentRefresher: Send + Sync + 'static {
    /// One pass, waiting `pause` after each agent it wrote.
    async fn refresh(&self, pause: Duration);
}

/// Default of [`CloudAgentRefreshConfig::interval`], seconds: five minutes, about the time a rollout takes.
pub const DEFAULT_CLOUD_AGENT_REFRESH_INTERVAL_SECS: u64 = 300;
/// Default of [`CloudAgentRefreshConfig::pause`], milliseconds. An agent whose stop is lifted starts, and every
/// start takes a server and a certificate, so they come one by one.
pub const DEFAULT_CLOUD_AGENT_REFRESH_PAUSE_MS: u64 = 5000;

/// Tunables of the loop.
#[derive(Debug, Clone)]
pub struct CloudAgentRefreshConfig {
    /// How long it waits before each pass.
    pub interval: Duration,
    /// How long a pass waits after an agent it wrote.
    pub pause: Duration,
}

impl Default for CloudAgentRefreshConfig {
    fn default() -> Self {
        CloudAgentRefreshConfig {
            interval: Duration::from_secs(DEFAULT_CLOUD_AGENT_REFRESH_INTERVAL_SECS),
            pause: Duration::from_millis(DEFAULT_CLOUD_AGENT_REFRESH_PAUSE_MS),
        }
    }
}

/// The worker. See the module documentation.
pub struct CloudAgentRefreshWorker<A: CloudAgentRefresher> {
    app: Arc<A>,
    cfg: CloudAgentRefreshConfig,
}

impl<A: CloudAgentRefresher> CloudAgentRefreshWorker<A> {
    /// A loop over `app`.
    pub fn new(app: Arc<A>, cfg: CloudAgentRefreshConfig) -> Arc<Self> {
        Arc::new(CloudAgentRefreshWorker { app, cfg })
    }

    /// Runs until `shutdown` is cancelled. A write cut by the shutdown is made again by a later pass.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = tokio::time::sleep(self.cfg.interval) => {}
            }
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = self.app.refresh(self.cfg.pause) => {}
            }
        }
    }
}
