//! The app-owned storage gate must revalidate its original launch after every wait.

use crate::{im::app_runtime::ImLease, SdkResult};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};

/// Keeps unbind's directory deletion and group operation storage in one serialization domain.
pub(super) struct NativeAppBinding {
    app_files: Arc<Mutex<()>>,
    lease: ImLease,
}

impl NativeAppBinding {
    /// Retains the exact launch lease instead of borrowing a later account's authorization.
    pub(super) fn new(app_files: Arc<Mutex<()>>, lease: ImLease) -> Self {
        Self { app_files, lease }
    }

    /// Checks authorization after the storage gate becomes available.
    pub(super) async fn lock(&self) -> SdkResult<OwnedMutexGuard<()>> {
        let turn = self.app_files.clone().lock_owned().await;
        self.check()?;
        Ok(turn)
    }

    /// Rechecks the original launch after executor waits or a delayed network response.
    pub(super) fn check(&self) -> SdkResult<()> {
        self.lease.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use tokio_util::sync::CancellationToken;

    /// Waiting for another file operation cannot preserve a launch closed during that wait.
    #[tokio::test]
    async fn should_refuse_storage_after_the_waiting_launch_ticket_is_closed() {
        // given
        let gate = Arc::new(Mutex::new(()));
        let held = gate.clone().lock_owned().await;
        let ticket = CancellationToken::new();
        let binding = NativeAppBinding::new(
            gate,
            ImLease::new(
                CancellationToken::new(),
                ticket.clone(),
                crate::time::utc_now() + chrono::Duration::minutes(1),
                [0; 32],
            ),
        );
        // when
        let waiting = binding.lock();
        tokio::pin!(waiting);
        assert!(waiting.as_mut().now_or_never().is_none());
        ticket.cancel();
        drop(held);
        // then
        assert_eq!(waiting.await.unwrap_err().error_code(), 1302);
    }

    /// An acquired gate is not authorization to use a subsequently invalidated launch.
    #[tokio::test]
    async fn should_recheck_a_live_launch_after_its_binding_is_revoked() {
        // given
        let app = CancellationToken::new();
        let binding = NativeAppBinding::new(
            Arc::new(Mutex::new(())),
            ImLease::new(
                app.clone(),
                CancellationToken::new(),
                crate::time::utc_now() + chrono::Duration::minutes(1),
                [0; 32],
            ),
        );
        let _turn = binding.lock().await.unwrap();
        binding.check().unwrap();
        // when
        app.cancel();
        // then
        assert_eq!(binding.check().unwrap_err().error_code(), 9010);
    }
}
