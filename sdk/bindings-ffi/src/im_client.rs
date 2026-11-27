//! Native host entry point for an authenticated Wire2 IM session.

use crate::error::{FfiResult, SdkError};
use crate::messaging::{map_channel_session_error, resolve_protocol_ws_url};
use crate::runtime::RUNTIME;
use im_protocol::client::ClientConfig;
use im_protocol::wire2::{channel::now_us, control::MESSAGE_ENVELOPE_V2};
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::{UpdatesConfig, UpdatesStorageBackend, UpdatesStorageFactory};
use mp_sdk_core::wire2_config::Wire2Settings;
use mp_sdk_core::{PushTokenProvider, SdkApi};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Notification provider and environment used by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImPushTokenProvider {
    Apns,
    ApnsSandbox,
    Fcm,
    Harmony,
}

impl From<ImPushTokenProvider> for PushTokenProvider {
    /// Convert the exported channel to the core registration provider.
    fn from(provider: ImPushTokenProvider) -> Self {
        match provider {
            ImPushTokenProvider::Apns => Self::Apns,
            ImPushTokenProvider::ApnsSandbox => Self::ApnsSandbox,
            ImPushTokenProvider::Fcm => Self::Fcm,
            ImPushTokenProvider::Harmony => Self::Harmony,
        }
    }
}

struct HostImSession {
    runtime: ProtocolClientRuntime,
    api: SdkApi,
}

/// A host-owned IM session for one app and authenticated device.
pub struct ImClient {
    session: Mutex<Option<HostImSession>>,
}

impl ImClient {
    /// Open a Wire2 session with the host's device key and server trust settings.
    pub fn new(app_id: i64, server_url: String, credentials_json: String) -> FfiResult<Self> {
        if app_id <= 0 {
            return Err(SdkError::InvalidInput);
        }
        let url = resolve_protocol_ws_url(&server_url)?;
        let credentials =
            serde_json::from_str(&credentials_json).map_err(|_| SdkError::InvalidInput)?;
        let settings =
            Wire2Settings::from_auth_json(&credentials).map_err(map_channel_session_error)?;
        if settings.access_token.is_none() {
            return Err(SdkError::AuthenticationError);
        }
        let mut wire = settings
            .wire_client_config(now_us())
            .map_err(map_channel_session_error)?;
        wire.capabilities.push(MESSAGE_ENVELOPE_V2.into());
        RUNTIME.block_on(async move {
            let storage = UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, app_id)
                .map_err(map_channel_session_error)?;
            let runtime = ProtocolClientRuntime::connect_with_client_config(
                TransportConfig {
                    server_url: url,
                    preferred_transport: Some(TransportType::WebSocket),
                    ..Default::default()
                },
                ClientConfig {
                    wire: Some(wire),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_channel_session_error)?;
            runtime
                .set_app_id(app_id)
                .map_err(map_channel_session_error)?;
            let started = runtime.client().start().await;
            let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
            if started.is_err() || transport.envelope_sync_scope().is_none() {
                if runtime.disconnect().await.is_err() {
                    tracing::debug!(app_id, "failed IM connection already closing");
                }
                return Err(SdkError::AuthenticationError);
            }
            let api = SdkApi::with_updates_runtime(storage, transport, &UpdatesConfig::default())
                .with_app_id(app_id);
            runtime.start_receive_loop();
            tracing::debug!(app_id, "native IM session connected");
            Ok(Self {
                session: Mutex::new(Some(HostImSession { runtime, api })),
            })
        })
    }

    /// Register or replace the notification token for this host device.
    pub fn register_push_token(
        &self,
        provider: ImPushTokenProvider,
        token: String,
    ) -> FfiResult<()> {
        RUNTIME.block_on(async {
            let session = self.session.lock().await;
            let session = session.as_ref().ok_or(SdkError::NotInitialized)?;
            session
                .api
                .register_host_push_token(provider.into(), token)
                .await
                .map_err(map_channel_session_error)
        })
    }

    /// Detach only this account's device relations before invalidating the session.
    pub fn on_host_logout(&self) -> FfiResult<()> {
        RUNTIME.block_on(async {
            let mut session = self.session.lock().await;
            if let Some(current) = session.as_ref() {
                current
                    .api
                    .logout_host_account()
                    .await
                    .map_err(map_channel_session_error)?;
            }
            if let Some(current) = session.take() {
                current
                    .runtime
                    .disconnect()
                    .await
                    .map_err(map_channel_session_error)?;
            }
            Ok(())
        })
    }
}

impl Drop for ImClient {
    /// Release the transport when a host drops the handle without logging out.
    fn drop(&mut self) {
        if let Some(session) = self.session.get_mut().take() {
            RUNTIME.spawn(async move {
                if session.runtime.disconnect().await.is_err() {
                    tracing::debug!("native IM transport already closing");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A native host must supply a positive app before any connection is opened.
    #[test]
    fn should_reject_invalid_native_im_app_before_connecting() {
        assert!(matches!(
            ImClient::new(0, "ws://127.0.0.1:1/ws".into(), "{}".into()),
            Err(crate::error::SdkError::InvalidInput),
        ));
    }
}
