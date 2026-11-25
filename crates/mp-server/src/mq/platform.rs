//! Process-wide bus for ephemeral platform notifications.

use std::sync::Arc;
use tokio::{sync::OnceCell, time::timeout};

use super::{HealthStatus, MqBackend, MqClient, MqConfig, MqError, MqResult};

/// Holds the validated bus selection and connects on demand.
pub struct PlatformBus {
    config: MqConfig,
    client: OnceCell<Arc<MqClient>>,
}

impl PlatformBus {
    /// Resolve a validated selector without contacting the broker.
    pub fn from_env(backend: MqBackend) -> MqResult<Self> {
        let mut config = MqConfig {
            backend,
            client_id: Some("mp-platform".into()),
            connect_timeout_ms: 1_000,
            ..MqConfig::default()
        };
        match backend {
            MqBackend::Basu => {}
            MqBackend::Nats => configure_nats(&mut config)?,
            _ => return Err(MqError::configuration("MQ_BACKEND must be basu or nats")),
        }
        // The platform bus carries lossy notifications, so use core NATS subjects.
        config.nats.use_jetstream = false;
        Ok(Self {
            config,
            client: OnceCell::new(),
        })
    }

    /// Open or reuse the process's client. A failed initialization can be retried.
    pub async fn client(&self) -> MqResult<Arc<MqClient>> {
        let client = timeout(
            self.config.connect_timeout(),
            self.client.get_or_try_init(|| async {
                let client = MqClient::new(self.config.clone()).await?;
                tracing::debug!(backend = %self.config.backend, "platform message bus connected");
                Ok::<_, MqError>(Arc::new(client))
            }),
        )
        .await
        .map_err(|_| MqError::timeout("platform message bus connection timed out"))??;
        Ok(client.clone())
    }

    /// Report the readiness of the same bus used by notification callers.
    pub async fn health_check(&self) -> MqResult<HealthStatus> {
        self.client().await?.health_check().await
    }
}

/// Read and validate the NATS endpoint without logging connection credentials.
#[cfg(feature = "mq-nats")]
fn configure_nats(config: &mut MqConfig) -> MqResult<()> {
    let url = match std::env::var("NATS_URL") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "nats://127.0.0.1:4222".into(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(MqError::configuration(
                "NATS_URL is not a valid NATS address",
            ));
        }
    };
    let address = url
        .parse::<async_nats::ServerAddr>()
        .map_err(|_| MqError::configuration("NATS_URL is not a valid NATS address"))?;
    if address.host().is_empty() {
        return Err(MqError::configuration(
            "NATS_URL is not a valid NATS address",
        ));
    }
    config.endpoint = url;
    Ok(())
}

/// Report an unsupported selector to any caller constructing the bus directly.
#[cfg(not(feature = "mq-nats"))]
fn configure_nats(_config: &mut MqConfig) -> MqResult<()> {
    Err(MqError::configuration(
        "MQ_BACKEND requires the mq-nats Cargo feature",
    ))
}
