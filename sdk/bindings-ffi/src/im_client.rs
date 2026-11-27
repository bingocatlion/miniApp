//! Native host entry point for an authenticated Wire2 IM session.

use crate::error::{FfiResult, SdkError};
use crate::messaging::{map_channel_session_error, resolve_protocol_ws_url};
use crate::runtime::RUNTIME;
use im_protocol::client::ClientConfig;
use im_protocol::wire2::{channel::now_us, control::MESSAGE_ENVELOPE_V2};
use mp_sdk_core::group_channel_session::{ProtocolClientRpcTransport, SessionRpcTransport};
use mp_sdk_core::im::credentials::{ImCredentialProvider, ImDeviceSigner};
use mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime;
use mp_sdk_core::platform_adapter::TransportType;
use mp_sdk_core::transport_manager::TransportConfig;
use mp_sdk_core::updates::{UpdatesConfig, UpdatesStorageBackend, UpdatesStorageFactory};
use mp_sdk_core::wire2_config::Wire2Settings;
use mp_sdk_core::{PushTokenProvider, SdkApi};
use std::sync::Arc;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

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

/// Platform-keystore signer for a bound IM device.
pub trait PlatformImDeviceSigner: Send + Sync {
    /// Returns the 64-byte Ed25519 signature for the canonical proof.
    fn sign_im_device_proof(&self, input: Vec<u8>) -> FfiResult<Vec<u8>>;
}

struct HostDeviceSigner(Arc<dyn PlatformImDeviceSigner>);

#[async_trait::async_trait]
impl ImDeviceSigner for HostDeviceSigner {
    /// Calls the platform keystore on a blocking worker so the Wire2 reader can keep running.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
        use mp_sdk_core::errors::SdkError as CoreError;

        let signer = self.0.clone();
        let input = input.to_vec();
        let signature = tokio::task::spawn_blocking(move || signer.sign_im_device_proof(input))
            .await
            .map_err(|_| CoreError::InternalError("IM device signer task failed".into()))?
            .map_err(|_| CoreError::Auth("host IM device signer refused the proof".into()))?;
        signature
            .try_into()
            .map_err(|_| CoreError::Auth("invalid host IM device signature length".into()))
    }
}

/// A host-owned IM session for one app and authenticated device.
pub struct ImClient {
    session: Mutex<Option<HostImSession>>,
}

impl ImClient {
    /// Opens IM from platform authorization using the host's enrolled device signer.
    ///
    /// The SDK exchanges the authorization, connects to Auth's WSS endpoint and renews its
    /// Wire2 session for the lifetime of this handle.
    pub fn from_platform(
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        device_signer: Arc<dyn PlatformImDeviceSigner>,
    ) -> FfiResult<Self> {
        let mut device_session = Zeroizing::new(device_session);
        let mut app_access_token = app_access_token.map(Zeroizing::new);
        let noise_key = Zeroizing::new(noise_private_key);
        let noise_key = Zeroizing::new(
            <[u8; 32]>::try_from(noise_key.as_slice()).map_err(|_| SdkError::InvalidInput)?,
        );
        RUNTIME.block_on(async move {
            let provider =
                ImCredentialProvider::new(&auth_origin).map_err(map_channel_session_error)?;
            let (runtime, _renewals) = provider
                .connect(
                    &wire_app_ref,
                    std::mem::take(&mut *device_session),
                    app_access_token
                        .as_mut()
                        .map(|token| std::mem::take(&mut **token)),
                    *noise_key,
                    HostDeviceSigner(device_signer),
                )
                .await
                .map_err(map_channel_session_error)?;
            let api = (|| {
                let app_id = runtime.app_id()?;
                let storage =
                    UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, app_id)?;
                let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
                Ok(
                    SdkApi::with_updates_runtime(storage, transport, &UpdatesConfig::default())
                        .with_app_id(app_id),
                )
            })();
            match api {
                Ok(api) => Ok(Self {
                    session: Mutex::new(Some(HostImSession { runtime, api })),
                }),
                Err(error) => {
                    if runtime.disconnect().await.is_err() {
                        tracing::debug!("native platform IM transport already closing");
                    }
                    Err(map_channel_session_error(error))
                }
            }
        })
    }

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
