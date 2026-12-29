//! What people sign for their API keys, in the composition root (ADR 0141): the model gateway behind `keyPledges.gateway`,
//! which checks a statement before it is kept and counts what the key uses. **Off unless that section is configured**.

use orch_leaf::Signing;
use orch_model_keys_gateway::{GatewayConfig, HttpKeyPayer};
use orch_ports::KeyPledges;

use crate::config::ConfigError;

/// What `keyPledges` says, in the terms of this process: the section of a valid file and the certificates it names, read.
#[derive(Clone)]
pub struct KeyPledgesSettings {
    section: orch_config::KeyPledges,
    gateway_ca: Option<String>,
}

impl std::fmt::Debug for KeyPledgesSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPledgesSettings")
            .field("section", &self.section)
            .finish_non_exhaustive()
    }
}

impl KeyPledgesSettings {
    /// The settings of a valid file, or `None` when `keyPledges` is absent.
    pub fn from_file(valid: &orch_config::Validated) -> Option<Self> {
        let ca = valid.secrets.key_pledges_gateway_ca.as_ref();
        Some(KeyPledgesSettings {
            section: valid.config.key_pledges.clone()?,
            gateway_ca: ca.map(|ca| ca.expose().to_owned()),
        })
    }

    /// Whether people make tasks: then a signed call to one is taken (ADR 0151).
    #[cfg(feature = "surface-webhook")]
    pub fn tasks(&self) -> bool {
        self.section.tasks
    }

    /// `kept` and `payer`, with what the section switches on.
    pub fn over(&self, kept: impl KeyPledges, payer: HttpKeyPayer) -> orch_app::KeyPledgeSettings {
        orch_app::KeyPledgeSettings::new(kept, payer)
            .with_schedules(self.section.schedules)
            .with_github_events(self.section.github_events)
            .with_tasks(self.section.tasks)
    }
}

/// The payer of `settings`, or `None` without the section.
///
/// # Errors
/// A configuration error for what the adapter refuses (an address, a name, a certificate) and for a process that holds no
/// leaf to sign with.
pub fn build(
    settings: Option<&KeyPledgesSettings>,
    signing: Option<Signing>,
) -> Result<Option<HttpKeyPayer>, ConfigError> {
    let invalid = |reason: String| ConfigError::Invalid {
        var: "keyPledges.gateway",
        reason,
    };
    let Some(settings) = settings else {
        return Ok(None);
    };
    let signing = signing.ok_or_else(|| {
        invalid("needs the orchestrator's own leaf (leaf.source): every call to the model gateway is signed with it".to_owned())
    })?;
    let gateway = &settings.section.gateway;
    let config = GatewayConfig {
        base_url: gateway.url.clone(),
        audience: gateway.audience.clone(),
        ca_pem: settings.gateway_ca.clone(),
    };
    HttpKeyPayer::new(&config, Some(signing))
        .map(Some)
        .map_err(|error| invalid(error.to_string()))
}
