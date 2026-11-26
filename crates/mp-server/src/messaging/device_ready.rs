//! Hooks for a durably recorded first synchronization.

use crate::async_job::{AsyncJob, AsyncJobHandler, AsyncJobRunner};
use async_trait::async_trait;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

const DEVICE_READY_KIND: &str = "im.device_ready";

/// Account authorization whose first synchronization reached the outbound queue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeviceReady {
    /// Tenant owning the job and authorization.
    #[serde(skip)]
    pub tenant_id: Uuid,
    /// Host protocol application.
    pub app_id: i64,
    /// Protocol account.
    pub user_id: i64,
    /// Account device.
    pub device_id: i64,
    /// Login that established its first synchronization baseline.
    pub auth_session_id: Uuid,
    /// Database time of the first synchronization in Unix milliseconds.
    pub at_ms: i64,
}

impl DeviceReady {
    /// Provides a stable welcome-message key per authorization.
    pub fn welcome_random_id(&self) -> i64 {
        let auth_id = self.auth_session_id.hyphenated().to_string();
        let digest = Sha256::new()
            .chain_update(b"welcome")
            .chain_update(self.user_id.to_be_bytes())
            .chain_update(self.device_id.to_be_bytes())
            .chain_update(auth_id.as_bytes())
            .finalize();
        let id = i64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
        if id == 0 {
            1
        } else {
            id
        }
    }

    /// Parses the persisted event, taking the tenant from the claimed queue row.
    fn from_job(job: AsyncJob) -> Result<Self, &'static str> {
        if job.kind != DEVICE_READY_KIND || job.params["response_enqueued"].as_bool() != Some(true)
        {
            return Err("ineligible DeviceReady job");
        }
        let mut event: Self =
            serde_json::from_value(job.params).map_err(|_| "invalid DeviceReady payload")?;
        event.tenant_id = job.tenant_id;
        if event.tenant_id.is_nil()
            || event.app_id <= 0
            || event.user_id <= 0
            || event.device_id <= 0
            || event.auth_session_id.is_nil()
            || event.at_ms <= 0
        {
            return Err("invalid DeviceReady scope");
        }
        Ok(event)
    }
}

/// A startup-registered callback for first synchronization.
#[async_trait]
pub trait DeviceReadyHook: Send + Sync {
    /// Stable callback name.
    fn name(&self) -> &'static str;

    /// Runs the callback. Repeated attempts for the same authorization must be idempotent.
    async fn on_device_ready(&self, event: &DeviceReady) -> Result<(), String>;
}

/// Hooks configured before the worker starts.
#[derive(Default)]
pub struct DeviceReadyHooks {
    hooks: Vec<Arc<dyn DeviceReadyHook>>,
}

impl DeviceReadyHooks {
    /// Registers a hook in dispatch order.
    pub fn register_device_ready_hook(
        &mut self,
        hook: Arc<dyn DeviceReadyHook>,
    ) -> Result<(), &'static str> {
        let name = hook.name();
        if name.is_empty() || self.hooks.iter().any(|existing| existing.name() == name) {
            return Err("DeviceReady hooks require distinct, nonempty names");
        }
        self.hooks.push(hook);
        Ok(())
    }

    /// Builds the leased worker that handles only DeviceReady jobs.
    pub fn into_worker(self) -> AsyncJobRunner {
        AsyncJobRunner::new(Arc::new(self)).only_kind(DEVICE_READY_KIND)
    }
}

#[async_trait]
impl AsyncJobHandler for DeviceReadyHooks {
    /// Invokes hooks in registration order and lets the queue retry after an error.
    async fn execute(&self, job: AsyncJob) -> Result<Option<String>, String> {
        let job_id = job.id;
        let attempt = job.attempts;
        let event = DeviceReady::from_job(job)?;
        for hook in &self.hooks {
            let name = hook.name();
            if let Err(error) = hook.on_device_ready(&event).await {
                tracing::warn!(%job_id, attempt, hook = name, "IM DeviceReady hook failed");
                return Err(error);
            }
            tracing::debug!(%job_id, attempt, hook = name, app_id = event.app_id, "IM DeviceReady hook completed");
        }
        Ok(None)
    }
}
