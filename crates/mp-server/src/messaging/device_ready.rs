//! Platform async-job adapter for first-sync hooks.

use crate::async_job::{AsyncJob, AsyncJobHandler, AsyncJobRunner};
use async_trait::async_trait;
use mp_im::device_ready::{DeviceReadyHooks as SharedHooks, DEVICE_READY_KIND};
use std::sync::Arc;

pub use mp_im::device_ready::{DeviceReady, DeviceReadyHook};

/// Adapts the shared IM hooks to the platform worker's lease and retry policy.
#[derive(Default)]
pub struct DeviceReadyHooks(SharedHooks);

impl DeviceReadyHooks {
    /// Registers a hook in dispatch order.
    pub fn register_device_ready_hook(
        &mut self,
        hook: Arc<dyn DeviceReadyHook>,
    ) -> Result<(), &'static str> {
        self.0.register_device_ready_hook(hook)
    }

    /// Builds the leased worker that handles only DeviceReady jobs.
    pub fn into_worker(self) -> AsyncJobRunner {
        AsyncJobRunner::new(Arc::new(self)).only_kind(DEVICE_READY_KIND)
    }
}

#[async_trait]
impl AsyncJobHandler for DeviceReadyHooks {
    /// Validates the claimed kind and forwards the trusted tenant and payload to IM.
    async fn execute(&self, job: AsyncJob) -> Result<Option<String>, String> {
        if job.kind != DEVICE_READY_KIND {
            return Err("ineligible DeviceReady job".into());
        }
        let event = DeviceReady::from_released_payload(job.tenant_id, job.params)?;
        tracing::debug!(job_id = %job.id, attempt = job.attempts, app_id = event.app_id, "dispatching IM DeviceReady hooks");
        self.0.dispatch(&event).await?;
        Ok(None)
    }
}
