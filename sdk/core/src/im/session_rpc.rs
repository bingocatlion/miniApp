//! Awaitable IM requests shared by discovery, account operations and synchronization.

use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use im_protocol::client::{
    InMemoryClientStorage, InMemoryStateManager, MessageClient, ResponseCallback,
};
use im_protocol::protocol::{api_response, ApiError, ApiRequest, ApiResponse};
use tokio::sync::oneshot;
#[cfg(target_arch = "wasm32")]
use tracing::info;

use crate::errors::{Result, SdkError};
use crate::im::adapter::{AccountWakeupHandler, ProtocolClientRuntime, TransportManagerConnection};
use crate::time::timeout;

type RuntimeMessageClient =
    MessageClient<TransportManagerConnection, InMemoryClientStorage, InMemoryStateManager>;

/// Sends IM RPCs and exposes synchronization hooks for the authenticated connection.
#[async_trait(?Send)]
pub trait SessionRpcTransport: Send + Sync {
    /// Attaches SDK catch-up to notifications on transports that receive Wire2 WAKEUP.
    fn register_account_wakeup_handler(&self, _handler: Weak<dyn AccountWakeupHandler>) {}

    /// Schedules a pending Wire2 dialog page on the registered runtime.
    fn schedule_dialog_snapshot(&self) {}

    /// Wakes the registered runtime to confirm a committed device inbox batch.
    fn schedule_inbox_confirmation(&self) {}

    /// Wakes the runtime to handle a QTS gap independently of other account queues.
    fn schedule_inbox_gap(&self) {}

    /// Captures the Wire2 link that can deliver and confirm device inbox entries.
    fn wire2_sync_session(&self) -> Option<im_protocol::wire2::SessionHandle> {
        None
    }

    /// Reports a capability selected for the currently authenticated connection.
    fn has_negotiated_capability(&self, _name: &str) -> bool {
        false
    }

    /// Returns the authenticated storage identity for a negotiated v2 cursor.
    fn envelope_sync_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        None
    }

    /// Scope authorized for cached history and dialogs, including transient bearer loss when supported.
    fn envelope_history_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        if self.has_negotiated_capability(im_protocol::wire2::control::MESSAGE_ENVELOPE_V2) {
            self.envelope_sync_scope()
        } else {
            None
        }
    }

    /// Submits a request and returns its correlation ID.
    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64>;

    /// Submits a request and waits for its response bytes.
    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response start method_id={}", method_id);
        self.call(method_id, payload).await?;
        Err(SdkError::InternalError(
            "transport does not support awaiting rpc responses".into(),
        ))
    }

    /// Submits a full request envelope and waits for its response bytes.
    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        self.call_with_response(request.method_id, request.params)
            .await
    }
}

/// Wraps the protocol client and synchronization notifications of one IM runtime.
pub struct ProtocolClientRpcTransport {
    client: Arc<RuntimeMessageClient>,
    account_wakeup_handler: tokio::sync::watch::Sender<Option<Weak<dyn AccountWakeupHandler>>>,
    dialog_snapshot_wakeup: Arc<tokio::sync::Notify>,
    inbox_confirmation_wakeup: Arc<tokio::sync::Notify>,
    inbox_gap_wakeup: Arc<tokio::sync::Notify>,
}

impl ProtocolClientRpcTransport {
    /// Shares the runtime's client and synchronization hooks.
    pub fn from_runtime(runtime: &ProtocolClientRuntime) -> Self {
        Self {
            client: runtime.client(),
            account_wakeup_handler: runtime.account_wakeup_registration(),
            dialog_snapshot_wakeup: runtime.dialog_snapshot_wakeup(),
            inbox_confirmation_wakeup: runtime.inbox_confirmation_wakeup(),
            inbox_gap_wakeup: runtime.inbox_gap_wakeup(),
        }
    }

    /// Awaits a response with a Send future on the native protocol client.
    pub(crate) async fn request_response(
        &self,
        method_id: i32,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response start method_id={}", method_id);
        let (sender, receiver) = oneshot::channel();
        let callback: Box<dyn ResponseCallback> = Box::new(OneshotResponseCallback::new(sender));
        let request_id = self
            .client
            .send_request(method_id, payload, Some(callback))
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))?;
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call_with_response sent request_id={}", request_id);

        match timeout(std::time::Duration::from_secs(15), receiver).await {
            Ok(Ok(RpcCallbackOutcome::Success(data))) => Ok(data),
            Ok(Ok(RpcCallbackOutcome::Error { code, message })) => {
                Err(crate::SdkError::api_failure(code, message))
            }
            Ok(Ok(RpcCallbackOutcome::Timeout)) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc timeout: method_id={}, request_id={}",
                    method_id, request_id
                )))
            }
            Ok(Err(_)) => Err(SdkError::InternalError(format!(
                "rpc callback dropped: method_id={}, request_id={}",
                method_id, request_id
            ))),
            Err(_) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc response wait timeout: method_id={}, request_id={}",
                    method_id, request_id
                )))
            }
        }
    }
}

enum RpcCallbackOutcome {
    Success(Vec<u8>),
    Error { code: i32, message: String },
    Timeout,
}

struct OneshotResponseCallback {
    sender: Mutex<Option<oneshot::Sender<RpcCallbackOutcome>>>,
}

impl OneshotResponseCallback {
    /// Creates a single reply channel for one protocol request.
    fn new(sender: oneshot::Sender<RpcCallbackOutcome>) -> Self {
        Self {
            sender: Mutex::new(Some(sender)),
        }
    }

    /// Delivers the first terminal event received from the protocol client.
    fn complete(&self, outcome: RpcCallbackOutcome) {
        if let Ok(mut guard) = self.sender.lock() {
            if let Some(sender) = guard.take() {
                let _ = sender.send(outcome);
            }
        }
    }
}

/// Retains the protocol error's message and optional details.
fn format_api_error(error: &ApiError) -> String {
    if error.details.trim().is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.message, error.details)
    }
}

impl ResponseCallback for OneshotResponseCallback {
    /// Extracts the data bytes or protocol rejection from the response envelope.
    fn on_success(&self, response: &ApiResponse) {
        let outcome = match response.result.as_ref() {
            Some(api_response::Result::Data(data)) => RpcCallbackOutcome::Success(data.clone()),
            Some(api_response::Result::Error(error)) => RpcCallbackOutcome::Error {
                code: error.code,
                message: format_api_error(error),
            },
            None => RpcCallbackOutcome::Error {
                code: 500,
                message: "missing rpc response payload".into(),
            },
        };
        self.complete(outcome);
    }

    /// Delivers a protocol rejection received outside the success callback.
    fn on_error(&self, error: &ApiError) {
        self.complete(RpcCallbackOutcome::Error {
            code: error.code,
            message: format_api_error(error),
        });
    }

    /// Reports the protocol client's timeout to the waiting caller.
    fn on_timeout(&self) {
        self.complete(RpcCallbackOutcome::Timeout);
    }
}

#[async_trait(?Send)]
impl SessionRpcTransport for ProtocolClientRpcTransport {
    /// Replaces the catch-up handler for this authenticated runtime.
    fn register_account_wakeup_handler(&self, handler: Weak<dyn AccountWakeupHandler>) {
        self.account_wakeup_handler.send_replace(Some(handler));
    }

    /// Wakes the independent snapshot reader, coalescing repeated scheduling requests.
    fn schedule_dialog_snapshot(&self) {
        self.dialog_snapshot_wakeup.notify_one();
    }

    /// Schedules a confirmation without blocking the account or dialog loops.
    fn schedule_inbox_confirmation(&self) {
        self.inbox_confirmation_wakeup.notify_one();
    }

    /// Wakes the inbox reader to check the device's hold deadline.
    fn schedule_inbox_gap(&self) {
        self.inbox_gap_wakeup.notify_one();
    }

    /// Distinguishes authenticated Wire2 links for the same account and device.
    fn wire2_sync_session(&self) -> Option<im_protocol::wire2::SessionHandle> {
        if self.client.get_connection_state() != im_protocol::client::ConnectionState::Authenticated
        {
            return None;
        }
        self.client.session_handle()
    }

    /// Reads the selected capability from the active Wire2 session after server authentication.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        self.client.get_connection_state() == im_protocol::client::ConnectionState::Authenticated
            && self.client.session_handle().is_some_and(|handle| {
                let authenticated = handle.session.lock().is_authenticated();
                authenticated && handle.has_capability(name)
            })
    }

    /// Uses the app and references from the authenticated Wire2 session.
    fn envelope_sync_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        let (account_ref, device_ref) = self.client.authenticated_account_device_refs()?;
        Some(crate::wire2_config::EnvelopeSyncScope {
            app_id: self.client.app_id().ok()?,
            account_ref,
            device_ref,
        })
    }

    /// Keeps local reads bound to the authenticated runtime through an interrupted bearer.
    fn envelope_history_scope(&self) -> Option<crate::wire2_config::EnvelopeSyncScope> {
        let (app_id, account_ref, device_ref) = self.client.envelope_cache_identity()?;
        Some(crate::wire2_config::EnvelopeSyncScope {
            app_id,
            account_ref,
            device_ref,
        })
    }

    async fn call(&self, method_id: i32, payload: Vec<u8>) -> Result<i64> {
        #[cfg(target_arch = "wasm32")]
        info!("rpc.call start method_id={}", method_id);
        self.client
            .send_request(method_id, payload, None)
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))
    }

    async fn call_with_response(&self, method_id: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        self.request_response(method_id, payload).await
    }

    async fn call_api_request_with_response(&self, request: ApiRequest) -> Result<Vec<u8>> {
        #[cfg(target_arch = "wasm32")]
        info!(
            "rpc.call_api_request_with_response start method_id={}",
            request.method_id
        );
        let request_method_id = request.method_id;
        let (sender, receiver) = oneshot::channel();
        let callback: Box<dyn ResponseCallback> = Box::new(OneshotResponseCallback::new(sender));
        let request_id = self
            .client
            .send_api_request(request, Some(callback))
            .await
            .map_err(|err| SdkError::InternalError(format!("rpc call failed: {}", err)))?;
        #[cfg(target_arch = "wasm32")]
        info!(
            "rpc.call_api_request_with_response sent request_id={}",
            request_id
        );

        match timeout(std::time::Duration::from_secs(15), receiver).await {
            Ok(Ok(RpcCallbackOutcome::Success(data))) => Ok(data),
            Ok(Ok(RpcCallbackOutcome::Error { code, message })) => {
                Err(crate::SdkError::api_failure(code, message))
            }
            Ok(Ok(RpcCallbackOutcome::Timeout)) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc timeout: method_id={}, request_id={}",
                    request_method_id, request_id
                )))
            }
            Ok(Err(_)) => Err(SdkError::InternalError(format!(
                "rpc callback dropped: method_id={}, request_id={}",
                request_method_id, request_id
            ))),
            Err(_) => {
                let _ = self.client.rpc_client().cancel_request(request_id);
                Err(SdkError::Network(format!(
                    "rpc response wait timeout: method_id={}, request_id={}",
                    request_method_id, request_id
                )))
            }
        }
    }
}
