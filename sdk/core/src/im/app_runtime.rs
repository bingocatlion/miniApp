//! Wire2 runtime owned by a bound mini-app and its launch ticket.

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use im_protocol::client::ConnectionState as WireState;
use subtle::ConstantTimeEq;
use tokio::sync::{watch, Mutex};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use super::credentials::{CredentialExchange, ImCredentialProvider};
use crate::{
    app_session::AppSession,
    app_token::AppTokenProvider,
    device_session::DeviceSigner,
    errors::SdkError as ImError,
    im_protocol_adapter::ProtocolClientRuntime,
    readiness::{ConnectionState, ImState},
    SdkError, SdkResult,
};

// Leave room for the IM provider's 120-second renewal window and Auth request timeout.
const MIN_ACCESS_LIFETIME: Duration = Duration::from_secs(135);

/// Wire2 settings trusted by the host SDK instance.
pub(crate) struct AppImConfig {
    app_ref: String,
    noise: Zeroizing<[u8; 32]>,
}

impl AppImConfig {
    /// Takes the independent Noise key into a zeroizing buffer.
    pub(crate) fn new(app_ref: &str, noise: [u8; 32]) -> Self {
        Self {
            app_ref: app_ref.into(),
            noise: Zeroizing::new(noise),
        }
    }

    /// Rejects a missing Wire2 application reference during Foundation initialization.
    pub(crate) fn validate(&self) -> SdkResult<()> {
        if self.app_ref.trim().is_empty() {
            return Err(SdkError::ConfigurationError(
                "platform Wire2 App reference is required".into(),
            ));
        }
        Ok(())
    }
}

impl PartialEq for AppImConfig {
    /// Compares SDK initialization settings without exposing the supplied key.
    fn eq(&self, other: &Self) -> bool {
        self.app_ref == other.app_ref
            && bool::from(self.noise.as_slice().ct_eq(other.noise.as_slice()))
    }
}

/// Authorized IM runtime for one container.
pub struct AppImSession {
    runtime: ProtocolClientRuntime,
    lease: ImLease,
    renewals: watch::Receiver<Option<i64>>,
}

impl AppImSession {
    /// Borrows the authenticated runtime for trusted host-side SDK adapters.
    pub fn runtime(&self) -> SdkResult<&ProtocolClientRuntime> {
        self.lease.check()?;
        if self.renewals.has_changed().is_err() || self.runtime.reader_shutdown().is_cancelled() {
            return Err(SdkError::NetworkError(
                "application IM connection closed".into(),
            ));
        }
        Ok(&self.runtime)
    }

    /// Observes confirmed IM renewals on this specific channel.
    pub fn subscribe_renewals(&self) -> watch::Receiver<Option<i64>> {
        self.renewals.clone()
    }
}

impl AppSession {
    /// Opens or reuses the v2 IM channel for this admitted application container.
    pub async fn im(&self) -> SdkResult<Arc<AppImSession>> {
        let (sdk, slot) = self.im_context()?;
        let tokens = self.token_provider(&["im.session"])?;
        let mut current = slot.owned.lock().await;
        slot.lease.check()?;
        if let Some(im) = &*current {
            if im.runtime().is_ok() {
                return Ok(im.clone());
            }
        }
        let config = sdk.app_im.clone().ok_or_else(surface_disabled)?;
        let provider = ImCredentialProvider::new(sdk.auth_issuer().as_str())?;
        let signer = sdk.device_sessions()?.signer();
        let source = Arc::new(BoundImExchange {
            provider: provider.clone(),
            config: config.clone(),
            tokens,
            signer,
            lease: slot.lease.clone(),
        });
        let lease = slot.lease.clone();
        let (runtime, renewals) = provider
            .connect_with_exchange(
                &config.app_ref,
                move || source.next(),
                Some(Box::pin(async move {
                    lease.ended().await;
                })),
            )
            .await?;
        if let Err(error) = slot.lease.check() {
            if runtime.disconnect().await.is_err() {
                tracing::debug!("cancelled application IM transport already closing");
            }
            return Err(error);
        }
        let im = Arc::new(AppImSession {
            runtime,
            lease: slot.lease.clone(),
            renewals,
        });
        *current = Some(im.clone());
        Ok(im)
    }
}

/// Rechecks local authorization and acquires the current verified bearer pair per exchange.
struct BoundImExchange {
    provider: ImCredentialProvider,
    config: Arc<AppImConfig>,
    tokens: AppTokenProvider,
    signer: Arc<dyn DeviceSigner>,
    lease: ImLease,
}

impl BoundImExchange {
    /// Obtains authorization on the first handshake and again on every renewal.
    fn next(self: &Arc<Self>) -> CredentialExchange {
        let source = self.clone();
        Box::pin(async move {
            source.lease.check().map_err(im_error)?;
            let receipt = source
                .tokens
                .current_for(MIN_ACCESS_LIFETIME)
                .await
                .map_err(im_error)?;
            source.lease.check().map_err(im_error)?;
            let signer = &source.signer;
            source
                .provider
                .exchange(
                    receipt.device_session().token(),
                    Some(receipt.access_token()),
                    &source.config.noise,
                    |proof| async move { signer.sign(&proof).await.map_err(im_error) },
                )
                .await
        })
    }
}

/// Holds one connection attempt per binding generation and launch ticket.
pub(crate) struct ImSlot {
    lease: ImLease,
    owned: Mutex<Option<Arc<AppImSession>>>,
}

impl ImSlot {
    /// Records both revocation sources independently of network state.
    pub(crate) fn new(
        app: CancellationToken,
        ticket: CancellationToken,
        expires: DateTime<Utc>,
    ) -> Self {
        Self {
            lease: ImLease {
                app,
                ticket,
                expires,
            },
            owned: Mutex::new(None),
        }
    }

    /// Indicates whether this container can retain its IM runtime.
    pub(crate) fn is_admitted(&self) -> bool {
        self.lease.check().is_ok()
    }

    /// Reports the live connection without waiting for a pending handshake.
    pub(crate) fn readiness(&self) -> (ConnectionState, ImState) {
        if !self.is_admitted() {
            return (ConnectionState::Offline, ImState::Disabled);
        }
        let Ok(owned) = self.owned.try_lock() else {
            return (ConnectionState::Connecting, ImState::Syncing);
        };
        let Some(runtime) = owned.as_ref().and_then(|im| im.runtime().ok()) else {
            return (ConnectionState::Offline, ImState::Disabled);
        };
        match runtime.client().get_connection_state() {
            WireState::Authenticated => (ConnectionState::Online, ImState::Syncing),
            WireState::Connecting | WireState::Connected | WireState::Authenticating => {
                (ConnectionState::Connecting, ImState::Syncing)
            }
            WireState::Reconnecting | WireState::Error(_) => {
                (ConnectionState::Degraded, ImState::Recovering)
            }
            WireState::Disconnected => (ConnectionState::Offline, ImState::Recovering),
        }
    }
}

#[derive(Clone)]
struct ImLease {
    app: CancellationToken,
    ticket: CancellationToken,
    expires: DateTime<Utc>,
}

impl ImLease {
    /// Detects invalidation before attempting to use or renew the channel.
    fn check(&self) -> SdkResult<()> {
        if self.app.is_cancelled() {
            return Err(SdkError::Api {
                code: 9010,
                message: "application IM session is no longer bound".into(),
            });
        }
        if self.ticket.is_cancelled() || self.expires <= crate::time::utc_now() {
            return Err(crate::mini_updates::launch::ticket_mismatch());
        }
        Ok(())
    }

    /// Waits for unbind, explicit ticket closure or its original deadline.
    async fn ended(&self) {
        let remaining = (self.expires - crate::time::utc_now())
            .to_std()
            .unwrap_or_default();
        tokio::select! {
            () = self.app.cancelled() => {},
            () = self.ticket.cancelled() => {},
            () = crate::time::sleep(remaining) => {},
        }
    }
}

/// Keeps public API codes and classifies transient OAuth transport failures for renewal.
fn im_error(error: SdkError) -> ImError {
    match error {
        SdkError::Api { code, message } => ImError::Api { code, message },
        SdkError::NetworkError(message) => ImError::Network(message),
        SdkError::Timeout => ImError::Network("application IM authorization timed out".into()),
        other => ImError::Auth(other.to_string()),
    }
}

/// Reports missing host IM settings through the platform SDK error dictionary.
pub(crate) fn surface_disabled() -> SdkError {
    SdkError::Api {
        code: 9012,
        message: "application IM is not configured".into(),
    }
}
