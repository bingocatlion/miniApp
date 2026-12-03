//! Bridges cached mapped credentials through the foreign host's event loop.

use std::{future::Future, pin::Pin, sync::Arc};

use mp_sdk_core::app_session::{HostTokenRefreshReason, HostUserTokenProvider};
use serde::Deserialize;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{ports::HostPorts, threading::mark_current_thread_as_blocking_pool};

#[derive(Deserialize)]
struct CachedToken {
    token: String,
}

pub(super) struct PortHostTokenProvider {
    pub(super) ports: Arc<dyn HostPorts>,
    pub(super) stopped: CancellationToken,
    pub(super) runtime: Handle,
}

impl HostUserTokenProvider for PortHostTokenProvider {
    /// Waits for the foreign cache read on the marked blocking pool.
    fn read_cached_token(&self) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        let ports = self.ports.clone();
        let stopped = self.stopped.clone();
        Box::pin(async move {
            self.runtime
                .spawn_blocking(move || {
                    mark_current_thread_as_blocking_pool();
                    if stopped.is_cancelled() {
                        return None;
                    }
                    let response = match ports.call("auth.host_user_token.current", "{}") {
                        Ok(response) => response?,
                        Err(error) => {
                            tracing::debug!(
                                code = error.code,
                                "mapped host token cache unavailable"
                            );
                            return None;
                        }
                    };
                    let response = Zeroizing::new(response);
                    serde_json::from_str::<CachedToken>(&response)
                        .ok()
                        .map(|value| value.token)
                })
                .await
                .ok()
                .flatten()
        })
    }

    /// Queues notification after the device gate is released so the host can call back into SDK.
    fn request_refresh(&self, reason: HostTokenRefreshReason) {
        let ports = self.ports.clone();
        let stopped = self.stopped.clone();
        let request = match reason {
            HostTokenRefreshReason::Rejected => r#"{"reason":"rejected"}"#,
        };
        self.runtime.spawn_blocking(move || {
            mark_current_thread_as_blocking_pool();
            if !stopped.is_cancelled() {
                if let Err(error) = ports.call("auth.host_user_token.refresh", request) {
                    tracing::debug!(code = error.code, "mapped host refresh notification failed");
                }
            }
        });
    }
}
