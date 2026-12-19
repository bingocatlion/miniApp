//! Wire2 runtime owned by a bound mini-app and its launch ticket.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use chrono::{DateTime, Utc};
use im_protocol::client::ConnectionState as WireState;
use im_protocol::protocol::{
    message_envelope, AccountUnregisterDeviceRequest, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, MessagesSendRequest, MessagesSendResponse,
};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{watch, Mutex};
use tokio_util::sync::{CancellationToken, DropGuard};
use url::Url;
use zeroize::Zeroizing;

mod messages;
pub use messages::{AppImMessage, AppImMessageEvent, AppImMessages};

#[cfg(not(target_arch = "wasm32"))]
use super::adapter::AccountSendQueue;
use super::adapter::ProtocolClientRuntime;
use super::credentials::{
    validate_expected_gateway, CredentialExchange, ImCredentialProvider, ImCredentials,
};
use super::encryption_disabled;
use super::group::{AccountSession, ProtocolClientRpcTransport, SessionRpcTransport};
#[cfg(not(target_arch = "wasm32"))]
use super::group_operations::{
    GroupCreationStatus, GroupInvitationStatus, GroupRemovalStatus, GroupRoleStatus,
    NativeGroupOperations,
};
use super::outbox::plain_text_envelope;
#[cfg(not(target_arch = "wasm32"))]
use super::outbox::AppOutbox;
pub use super::outbox::AppOutboxStatus;
#[cfg(target_arch = "wasm32")]
use super::outbox::BrowserImOutbox;
use super::sync::updates::{
    SdkUpdate, UpdateListener, UpdatesConfig, UpdatesStorage, UpdatesStorageBackend,
    UpdatesStorageFactory,
};
use super::transport::wire2::EnvelopeSyncScope;
pub use super::ImEncryption;
use crate::{
    app_namespace::AppNamespace,
    app_session::{AppLifetime, AppSession},
    app_token::AppTokenProvider,
    device_session::{DeviceSession, DeviceSigner},
    errors::SdkError as ImError,
    readiness::{ConnectionState, ImState},
    sdk_api::SdkApi,
    MpSdk, SdkError, SdkResult,
};

// Leave room for the IM provider's 120-second renewal window and Auth request timeout.
const MIN_ACCESS_LIFETIME: Duration = Duration::from_secs(135);

/// Wire2 settings trusted by the host SDK instance.
pub(crate) struct AppImConfig {
    app_ref: String,
    noise: Zeroizing<[u8; 32]>,
    expected_gateway: Option<Url>,
}

impl AppImConfig {
    /// Takes the independent Noise key into a zeroizing buffer.
    pub(crate) fn new(app_ref: &str, noise: [u8; 32]) -> Self {
        Self {
            app_ref: app_ref.into(),
            noise: Zeroizing::new(noise),
            expected_gateway: None,
        }
    }

    /// Validates the trusted endpoint before SDK initialization.
    pub(crate) fn with_expected_gateway(mut self, endpoint: Url) -> SdkResult<Self> {
        validate_expected_gateway(&endpoint)?;
        self.expected_gateway = Some(endpoint);
        Ok(self)
    }

    /// Applies the same endpoint check to every credential exchange for this SDK.
    fn credential_provider(&self, auth_origin: &Url) -> SdkResult<ImCredentialProvider> {
        let provider = ImCredentialProvider::new(auth_origin.as_str())?;
        match &self.expected_gateway {
            Some(endpoint) => Ok(provider.with_expected_gateway(endpoint.clone())?),
            None => Ok(provider),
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
            && self.expected_gateway == other.expected_gateway
            && bool::from(self.noise.as_slice().ct_eq(other.noise.as_slice()))
    }
}

/// Authorized IM runtime for one container.
pub struct AppImSession {
    runtime: ProtocolClientRuntime,
    messages: AccountSession,
    updates: SdkApi,
    device_gate: Arc<Mutex<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    outbox: AppOutbox,
    #[cfg(not(target_arch = "wasm32"))]
    group_operations: NativeGroupOperations,
    #[cfg(target_arch = "wasm32")]
    outbox: Arc<BrowserImOutbox>,
    lease: ImLease,
    renewals: watch::Receiver<Option<i64>>,
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
    p2p_exchange: Arc<BoundImExchange>,
}

#[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
struct PeerCertificate {
    transport: ProtocolClientRpcTransport,
    app_id: i64,
    account_id: i64,
    device_id: i64,
    wire: String,
}

impl AppImSession {
    /// Returns the authenticated Wire2 user ID while this application lease is valid.
    pub fn user_id(&self) -> SdkResult<i64> {
        self.lease.check()?;
        Ok(self.messages.user_id())
    }

    /// Persists a stable native group creation operation for replay, including while disconnected.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn queue_group_creation(
        &self,
        operation: uuid::Uuid,
        title: &str,
        invited_users: &[i64],
    ) -> SdkResult<()> {
        self.lease.check()?;
        self.group_operations
            .queue(operation, title, invited_users)
            .await
    }

    /// Reads the retained native group result without treating a transport ID as confirmation.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn group_creation_status(
        &self,
        operation: uuid::Uuid,
    ) -> SdkResult<Option<GroupCreationStatus>> {
        self.lease.check()?;
        self.group_operations.status(operation).await
    }

    /// Persists one native group invitation for replay on this authenticated app session.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn queue_group_invitation(
        &self,
        operation: uuid::Uuid,
        group_id: i64,
        invited_user: i64,
    ) -> SdkResult<()> {
        self.lease.check()?;
        let outcome = self
            .group_operations
            .queue_invitation(operation, group_id, invited_user)
            .await;
        self.lease.check()?;
        outcome
    }

    /// Reads the original invitation result while this launch remains authorized.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn group_invitation_status(
        &self,
        operation: uuid::Uuid,
    ) -> SdkResult<Option<GroupInvitationStatus>> {
        self.lease.check()?;
        let outcome = self.group_operations.invitation_status(operation).await;
        self.lease.check()?;
        outcome
    }

    /// Persists one native group removal for replay on this authenticated app session.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn queue_group_removal(
        &self,
        operation: uuid::Uuid,
        group_id: i64,
        removed_user: i64,
    ) -> SdkResult<()> {
        self.lease.check()?;
        let outcome = self
            .group_operations
            .queue_removal(operation, group_id, removed_user)
            .await;
        self.lease.check()?;
        outcome
    }

    /// Reads the original removal result while this launch remains authorized.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn group_removal_status(
        &self,
        operation: uuid::Uuid,
    ) -> SdkResult<Option<GroupRemovalStatus>> {
        self.lease.check()?;
        let outcome = self.group_operations.removal_status(operation).await;
        self.lease.check()?;
        outcome
    }

    /// Persists an administrator role change for replay on this authenticated app session.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn queue_group_role_change(
        &self,
        operation: uuid::Uuid,
        group_id: i64,
        target_user: i64,
        is_admin: bool,
    ) -> SdkResult<()> {
        self.lease.check()?;
        let outcome = self
            .group_operations
            .queue_role_change(operation, group_id, target_user, is_admin)
            .await;
        self.lease.check()?;
        outcome
    }

    /// Reads the original administrator operation receipt while this launch remains authorized.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn group_role_status(
        &self,
        operation: uuid::Uuid,
    ) -> SdkResult<Option<GroupRoleStatus>> {
        self.lease.check()?;
        let outcome = self.group_operations.role_status(operation).await;
        self.lease.check()?;
        outcome
    }

    /// Reads fresh authorized group metadata and roles under this session's original launch lease.
    pub async fn current_group_view(
        &self,
        group_id: i64,
    ) -> SdkResult<super::group_view::CurrentGroupView> {
        let transport = ProtocolClientRpcTransport::from_runtime(self.runtime()?);
        self.lease
            .guard_read(super::group_view::fetch_current_group(&transport, group_id))
            .await
    }

    /// Queues a private PLAIN text message under this application's authenticated account.
    pub async fn queue_text(
        &self,
        conversation: &str,
        id: uuid::Uuid,
        text: String,
    ) -> SdkResult<()> {
        self.lease.check()?;
        self.outbox
            .queue(
                id,
                plain_text_envelope(conversation, self.messages.user_id(), text)?,
            )
            .await
    }

    /// Suspends this application's Wire2 transport while its local lease remains valid.
    pub async fn disconnect(&self) -> SdkResult<()> {
        self.lease.check()?;
        self.runtime.suspend_application_bearer().await?;
        Ok(())
    }

    /// Persists a PLAIN message for transmission after a connection becomes available.
    pub async fn queue_message(
        &self,
        id: uuid::Uuid,
        envelope: im_protocol::protocol::MessageEnvelope,
    ) -> SdkResult<()> {
        self.lease.check()?;
        self.outbox.queue(id, envelope).await
    }

    /// Reads the local status of a previously queued message.
    pub async fn outbox_status(&self, id: uuid::Uuid) -> SdkResult<Option<AppOutboxStatus>> {
        self.lease.check()?;
        self.outbox.status(id).await
    }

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

    /// Registers the system notification token on this application's verified device.
    pub async fn register_push_token(
        &self,
        provider: crate::PushTokenProvider,
        token: String,
    ) -> SdkResult<()> {
        let _turn = self.device_gate.lock().await;
        self.runtime()?;
        self.updates.register_push_token(provider, token).await?;
        self.lease.check()
    }

    /// Sends canonical PLAIN envelopes on the current authenticated link.
    pub async fn send(&self, request: MessagesSendRequest) -> SdkResult<MessagesSendResponse> {
        self.runtime()?;
        if request
            .envelopes
            .iter()
            .any(|envelope| matches!(envelope.payload, Some(message_envelope::Payload::Sealed(_))))
        {
            return Err(encryption_disabled().into());
        }
        let response = self.messages.messages_send(request).await?;
        self.lease.check()?;
        Ok(response)
    }

    /// Reads PLAIN private history from verified coverage and group history from the active gateway.
    pub async fn history(
        &self,
        request: MessagesGetHistoryRequest,
    ) -> SdkResult<MessagesGetHistoryResponse> {
        self.lease
            .guard_read(async { Ok(self.updates.get_envelope_history(request).await?) })
            .await
    }

    /// Resolves an owned private history reference or an online-authorized basic-group target.
    pub fn history_conversation(
        &self,
        conversation: &str,
    ) -> SdkResult<im_protocol::protocol::ConversationRef> {
        self.lease.check()?;
        super::plain_conversation(conversation, self.messages.user_id())
    }

    /// Resolves a private conversation owned by this authenticated application account.
    pub fn private_conversation(
        &self,
        conversation: &str,
    ) -> SdkResult<im_protocol::protocol::ConversationRef> {
        self.lease.check()?;
        super::private_conversation(conversation, self.messages.user_id())
    }

    /// Schedules another account difference from the current committed cursor.
    pub fn catch_up(&self) -> SdkResult<()> {
        self.runtime()?.schedule_account_catch_up();
        Ok(())
    }

    /// Subscribes to events emitted by the application account's updates manager.
    pub fn register_update_listener(&self, listener: Arc<dyn UpdateListener>) -> SdkResult<()> {
        self.runtime()?;
        Ok(self.updates.register_update_listener(listener)?)
    }

    /// Removes a listener from this session, including after its transport closes.
    pub fn unregister_update_listener(&self, listener: &Arc<dyn UpdateListener>) -> SdkResult<()> {
        Ok(self.updates.unregister_update_listener(listener)?)
    }

    /// Obtains a current certificate tied to this authenticated Wire2 device.
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
    async fn current_peer_certificate(&self) -> SdkResult<PeerCertificate> {
        let transport = ProtocolClientRpcTransport::from_runtime(self.runtime()?);
        let identity = transport
            .envelope_sync_scope()
            .ok_or_else(|| SdkError::NetworkError("application IM connection closed".into()))?;
        let receipt = self.p2p_exchange.exchange().await?;
        if receipt.app_id != identity.app_id
            || Some(receipt.user_id) != identity.account_user_id()
            || im_protocol::wire2::auth::device_ref(receipt.device_id) != identity.device_ref
        {
            return Err(SdkError::AuthenticationError(
                "P2P credential does not match the active device".into(),
            ));
        }
        let wire = receipt.device_certificate.ok_or_else(|| {
            SdkError::api_failure(9012, "P2P device certificate unavailable".into())
        })?;
        self.runtime()?;
        Ok(PeerCertificate {
            transport,
            app_id: receipt.app_id,
            account_id: receipt.user_id,
            device_id: receipt.device_id,
            wire,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait(?Send)]
impl AccountSendQueue for AppImSession {
    /// Runs native outbox replay on the account runtime's local executor.
    async fn drive(&self) {
        drive_app_queues(
            &self.lease,
            self.outbox.drive(&self.messages),
            self.group_operations.drive(&self.runtime),
        )
        .await;
    }
}

/// Runs independent account queues until their original admitted launch ends.
#[cfg(not(target_arch = "wasm32"))]
async fn drive_app_queues(
    lease: &ImLease,
    messages: impl std::future::Future<Output = ()>,
    groups: impl std::future::Future<Output = ()>,
) {
    tokio::select! {
        biased;
        () = lease.ended() => {},
        () = async move { tokio::join!(messages, groups); } => {},
    }
}

impl AppSession {
    /// Subscribes to committed private messages for this launch before or after opening Wire2.
    pub fn subscribe_im_messages(&self) -> SdkResult<AppImMessages> {
        let (_, slot) = self.im_context()?;
        slot.lease.check()?;
        Ok(AppImMessages::new(
            slot.lease.clone(),
            slot.messages.subscribe(),
        ))
    }

    /// Opens or reuses the PLAIN Wire2 channel for this admitted application container.
    pub async fn im(&self) -> SdkResult<Arc<AppImSession>> {
        self.im_with_encryption(ImEncryption::Plain).await
    }

    /// Creates a direct-transport identity from the current bound device and Auth issuer keys.
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
    pub async fn p2p_certificate_identity(&self) -> SdkResult<crate::p2p::P2pCertificateIdentity> {
        let sdk = self.require_capability("p2p")?;
        let im = self.im().await?;
        let _turn = im.device_gate.lock().await;
        let certificate = im.current_peer_certificate().await?;
        let identity = certificate.verify_local(&sdk).await?;
        self.require_capability("p2p")?;
        im.runtime()?;
        Ok(identity)
    }

    /// Opens the application IM channel with the requested encryption mode.
    ///
    /// E2EE is reserved and returns 9012 before opening or reusing a channel.
    pub async fn im_with_encryption(
        &self,
        encryption: ImEncryption,
    ) -> SdkResult<Arc<AppImSession>> {
        encryption.check_supported()?;
        let (sdk, slot) = self.im_context()?;
        let tokens = self.token_provider(&["im.session"])?;
        let _connect = slot.connect.lock().await;
        slot.lease.check()?;
        let previous = slot.owned.lock().clone();
        if let Some(im) = &previous {
            if im.runtime().is_ok() {
                return Ok(im.clone());
            }
            im.runtime.reader_shutdown().cancelled().await;
        }
        let config = sdk.app_im.clone().ok_or_else(surface_disabled)?;
        let provider = config.credential_provider(sdk.auth_issuer())?;
        let signer = sdk.device_sessions()?.signer();
        let source = Arc::new(BoundImExchange {
            provider: provider.clone(),
            config: config.clone(),
            tokens,
            signer,
            lease: slot.lease.clone(),
            watches: slot.watches.clone(),
        });
        #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
        let p2p_exchange = source.clone();
        let lease = slot.lease.clone();
        let aborted = CancellationToken::new();
        let attempt = slot.opening(aborted.clone().drop_guard());
        let (runtime, renewals) = provider
            .connect_with_exchange(
                &config.app_ref,
                move || source.next(),
                Some(Box::pin(async move {
                    tokio::select! {
                        () = lease.ended() => {},
                        () = aborted.cancelled() => {},
                    }
                })),
                Some(slot.changed.clone()),
                previous.as_ref().map(|im| &im.runtime),
            )
            .await?;
        let im = match attach_account(
            &sdk,
            self.namespace(),
            &slot,
            &runtime,
            renewals,
            #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
            p2p_exchange,
        )
        .await
        {
            Ok(im) => Arc::new(im),
            Err(error) => {
                if runtime.disconnect().await.is_err() {
                    tracing::debug!("application IM transport already closing");
                }
                return Err(error);
            }
        };
        *slot.owned.lock() = Some(im.clone());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let queue: Arc<dyn AccountSendQueue> = im.clone();
            runtime.attach_account_send_queue(Arc::downgrade(&queue));
        }
        attempt.finish();
        im.runtime.schedule_account_catch_up();
        Ok(im)
    }

    /// Registers a native endpoint with a fresh certificate and proof from the enrolled device.
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
    pub async fn register_p2p_endpoint(
        &self,
        endpoint: im_protocol::protocol::P2pEndpointInfo,
        ttl_seconds: i64,
    ) -> SdkResult<im_protocol::protocol::P2pEndpointInfo> {
        let sdk = self.require_capability("p2p")?;
        let endpoint_id = &endpoint.endpoint_id;
        if endpoint_id.is_empty()
            || endpoint_id.len() > 128
            || !endpoint_id.bytes().all(|byte| byte.is_ascii_graphic())
            || ttl_seconds <= 0
        {
            return Err(SdkError::InvalidInput(
                "invalid P2P endpoint ID or lifetime".into(),
            ));
        }
        let im = self.im().await?;
        let _turn = im.device_gate.lock().await;
        let certificate = im.current_peer_certificate().await?;
        self.register_peer(&sdk, &im, certificate, endpoint, ttl_seconds)
            .await
    }

    /// Registers the same verified device certificate that the native listener presents.
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
    async fn register_peer(
        &self,
        sdk: &MpSdk,
        im: &AppImSession,
        certificate: PeerCertificate,
        endpoint: im_protocol::protocol::P2pEndpointInfo,
        ttl_seconds: i64,
    ) -> SdkResult<im_protocol::protocol::P2pEndpointInfo> {
        use im_protocol::protocol::{
            ApiMethodId, P2pDevicePeer, P2pPeerRegisterRequest, P2pPeerRegisterResponse,
        };
        use prost::Message;

        let endpoint_id = endpoint.endpoint_id.clone();
        let device = sdk.device_sessions()?;
        let signer = device.signer();
        let endpoint_sig = signer.sign(endpoint_id.as_bytes()).await?;
        self.require_capability("p2p")?;
        im.runtime()?;
        let request = P2pPeerRegisterRequest {
            peer: Some(P2pDevicePeer {
                app_id: certificate.app_id,
                account_id: certificate.account_id,
                device_id: certificate.device_id,
                endpoint: Some(endpoint),
                device_name: device.metadata().device.clone(),
                platform: device.metadata().platform.clone(),
                same_user: false,
            }),
            ttl_seconds,
            device_cert: certificate.wire,
            endpoint_sig: endpoint_sig.to_vec(),
        };
        tracing::debug!(
            app_id = certificate.app_id,
            "registering certified application peer"
        );
        let response = certificate
            .transport
            .call_with_response(
                ApiMethodId::ApiP2pPeerregister as i32,
                request.encode_to_vec(),
            )
            .await?;
        im.lease.check()?;
        let response = P2pPeerRegisterResponse::decode(response.as_slice())
            .map_err(|_| invalid_peer_reply())?;
        response
            .endpoint
            .filter(|endpoint| response.success && endpoint.endpoint_id == endpoint_id)
            .ok_or_else(invalid_peer_reply)
    }

    /// Starts and registers one certified listener for this launch ticket.
    #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
    pub(crate) async fn listen_p2p(&self) -> SdkResult<P2pListenerHandle> {
        use crate::p2p::P2pPeerId;

        let sdk = self.require_capability("p2p")?;
        let (_, slot) = self.im_context()?;
        let mut active = slot.p2p_listener.lock().await;
        slot.lease.check()?;
        if let Some(listener) = active.as_ref().filter(|listener| listener.reusable()) {
            return Ok(listener.handle.clone());
        }
        let im = self.im().await?;
        let _turn = im.device_gate.lock().await;
        let certificate = im.current_peer_certificate().await?;
        let identity = certificate.verify_local(&sdk).await?;
        slot.lease.check()?;
        let peer = P2pPeerId::new(
            certificate.app_id,
            certificate.account_id,
            certificate.device_id,
            "",
        );
        let (listener, endpoint) =
            P2pListener::start(sdk.runtime(), slot.lease.clone(), identity, peer).await?;
        self.register_peer(&sdk, &im, certificate, endpoint, P2P_REGISTRATION_SECONDS)
            .await?;
        slot.lease.check()?;
        listener.handle.check_running()?;
        let handle = listener.handle.clone();
        *active = Some(listener);
        Ok(handle)
    }
}

#[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
impl PeerCertificate {
    /// Verifies the current device certificate against the configured Auth issuer.
    async fn verify_local(&self, sdk: &MpSdk) -> SdkResult<crate::p2p::P2pCertificateIdentity> {
        let keys = sdk.auth().device_issuer_jwks(sdk.runtime()).await?;
        let signer = sdk.device_sessions()?.signer();
        Ok(crate::p2p::P2pCertificateIdentity::from_issuer_response(
            self.wire.clone(),
            signer,
            &keys,
        )?)
    }
}

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
mod p2p_listener;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub(crate) use p2p_listener::P2pListenerHandle;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
use p2p_listener::{P2pListener, P2P_REGISTRATION_SECONDS};

/// Reports a missing or inconsistent endpoint acknowledgement from the gateway.
#[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
fn invalid_peer_reply() -> SdkError {
    SdkError::SerializationError("invalid peer registration response".into())
}

/// Removes the exiting account's endpoint bindings even after its app channel disconnected.
pub(crate) async fn unregister_device_on_host_logout(
    sdk: &MpSdk,
    device: Arc<DeviceSession>,
) -> SdkResult<()> {
    let Some(config) = sdk.app_im.as_ref().filter(|_| device.user_ref().is_some()) else {
        return Ok(());
    };
    let provider = config.credential_provider(sdk.auth_issuer())?;
    let signer = sdk.device_sessions()?.signer();
    let exchange_config = config.clone();
    let exchange_provider = provider.clone();
    let exchange = move || -> CredentialExchange {
        let device = device.clone();
        let config = exchange_config.clone();
        let provider = exchange_provider.clone();
        let signer = signer.clone();
        Box::pin(async move {
            provider
                .exchange(device.token(), None, &config.noise, |proof| async move {
                    signer.sign(&proof).await.map_err(im_error)
                })
                .await
        })
    };
    let close = CancellationToken::new();
    let _close_on_cancel = close.clone().drop_guard();
    let (runtime, _renewals) = provider
        .connect_with_exchange(
            &config.app_ref,
            exchange,
            Some(Box::pin(close.cancelled_owned())),
            None,
            None,
        )
        .await?;
    let result = async {
        let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
        let user = transport
            .envelope_sync_scope()
            .and_then(|scope| scope.account_user_id())
            .ok_or_else(|| SdkError::AuthenticationError("invalid platform IM account".into()))?;
        AccountSession::with_transport(user, transport)
            .account_unregister_device(AccountUnregisterDeviceRequest {
                unregister_current_device: true,
                ..Default::default()
            })
            .await?;
        tracing::debug!("unregistered platform IM device endpoints on host logout");
        Ok(())
    }
    .await;
    if let Err(error) = runtime.disconnect().await {
        tracing::debug!(
            code = SdkError::from(error).error_code(),
            "closing IM logout transport"
        );
    }
    result
}

/// Wakes the application only when a synchronization outcome may change its readiness.
struct SyncReadiness(watch::Sender<()>);

impl UpdateListener for SyncReadiness {
    /// Publishes an invalidation after the difference has finished committing its cursor.
    fn on_update(&self, update: SdkUpdate) {
        if matches!(
            update,
            SdkUpdate::SyncCompleted { .. } | SdkUpdate::SyncError { .. }
        ) {
            self.0.send_replace(());
        }
    }
}

/// Attaches the canonical account RPCs and difference manager to this link's verified identity.
async fn attach_account(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    slot: &ImSlot,
    runtime: &ProtocolClientRuntime,
    renewals: watch::Receiver<Option<i64>>,
    #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))] p2p_exchange: Arc<BoundImExchange>,
) -> SdkResult<AppImSession> {
    let lease = &slot.lease;
    let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(runtime));
    let scope = transport
        .envelope_sync_scope()
        .ok_or_else(|| SdkError::NetworkError("application IM connection closed".into()))?;
    scope.validate(scope.app_id)?;
    let user_id = scope
        .account_user_id()
        .ok_or_else(|| SdkError::AuthenticationError("invalid platform IM account".into()))?;
    #[cfg(not(target_arch = "wasm32"))]
    let storage = open_account_storage(sdk, namespace, lease, &scope).await?;
    #[cfg(target_arch = "wasm32")]
    let storage = open_account_storage(sdk, namespace, slot, &scope)?;
    #[cfg(not(target_arch = "wasm32"))]
    let outbox = open_account_outbox(sdk, namespace, lease, &scope).await?;
    #[cfg(not(target_arch = "wasm32"))]
    let group_operations = open_account_group_operations(sdk, namespace, lease, &scope).await?;
    #[cfg(target_arch = "wasm32")]
    let outbox = {
        let storage_root = sdk.storage_root().to_string_lossy();
        let partition = browser_partition(sdk, namespace, &storage_root);
        BrowserImOutbox::attach_app(
            runtime,
            user_id,
            &partition,
            sdk.bindings.device_gate(),
            lease.clone(),
        )?
    };
    lease.check()?;
    let updates = SdkApi::with_updates_runtime(
        storage,
        transport.clone(),
        &UpdatesConfig {
            current_user_id: Some(user_id),
            ..Default::default()
        },
    )
    .with_app_id(scope.app_id);
    updates.register_update_listener(Arc::new(SyncReadiness(slot.changed.clone())))?;
    updates.register_update_listener(Arc::new(messages::AppMessageDispatch::new(
        user_id,
        slot.messages.clone(),
    )))?;
    tracing::debug!(
        app_id = scope.app_id,
        "application IM updates storage attached"
    );
    Ok(AppImSession {
        runtime: runtime.clone(),
        messages: AccountSession::with_transport(user_id, transport),
        updates,
        device_gate: sdk.bindings.device_gate(),
        outbox,
        #[cfg(not(target_arch = "wasm32"))]
        group_operations,
        lease: lease.clone(),
        renewals,
        #[cfg(all(feature = "p2p", not(target_arch = "wasm32")))]
        p2p_exchange,
    })
}

/// Names a browser database by its SDK instance, trusted authority and canonical mini-app.
#[cfg(target_arch = "wasm32")]
fn browser_partition<'a>(
    sdk: &'a MpSdk,
    namespace: &'a AppNamespace,
    storage_root: &'a str,
) -> [&'a str; 4] {
    [
        "miniapp",
        storage_root,
        sdk.auth_issuer().as_str(),
        namespace.app_id(),
    ]
}

/// Removes this application's browser outbox while unbind holds the application storage gate.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn clear_browser_outbox(sdk: &MpSdk, namespace: &AppNamespace) -> SdkResult<()> {
    let storage_root = sdk.storage_root().to_string_lossy();
    BrowserImOutbox::clear(&browser_partition(sdk, namespace, &storage_root)).await
}

/// Separates the cache by the launch ticket and the verified Wire2 App, account and device.
fn account_storage_name(scope: &EnvelopeSyncScope, container: &[u8; 32]) -> String {
    let mut digest = Sha256::new();
    digest.update(container);
    update_account_digest(&mut digest, scope);
    format!("im-{}.sqlite3", hex::encode(digest.finalize()))
}

/// Adds the canonical account and device identity to the namespaced storage key.
fn update_account_digest(digest: &mut Sha256, scope: &EnvelopeSyncScope) {
    digest.update(scope.app_id.to_be_bytes());
    for part in [&scope.account_ref, &scope.device_ref] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
}

/// Opens native App-owned storage while serializing file creation with unbind.
#[cfg(not(target_arch = "wasm32"))]
async fn open_account_storage(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    lease: &ImLease,
    scope: &EnvelopeSyncScope,
) -> SdkResult<Arc<dyn UpdatesStorage>> {
    let path = account_storage_name(scope, &lease.container);
    let app_id = scope.app_id;
    open_native_app_db(sdk, namespace, lease, path, move |path| {
        let path = path.to_str().ok_or_else(cache_open_error)?.to_owned();
        Ok(UpdatesStorageFactory::create(
            &UpdatesStorageBackend::Rusqlite { path },
            app_id,
        )?)
    })
    .await
}

/// Opens the outbox by account and device so a later ticket can deliver the same entries.
#[cfg(not(target_arch = "wasm32"))]
async fn open_account_outbox(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    lease: &ImLease,
    scope: &EnvelopeSyncScope,
) -> SdkResult<AppOutbox> {
    let mut digest = Sha256::new();
    digest.update(sdk.auth_issuer().as_str().as_bytes());
    update_account_digest(&mut digest, scope);
    let file = format!("imq-v1-{}.sqlite", hex::encode(digest.finalize()));
    let handle = sdk.runtime().clone();
    let app_files = sdk.bindings.device_gate();
    let owned_lease = lease.clone();
    open_native_app_db(sdk, namespace, lease, file, move |path| {
        AppOutbox::open_app(&path, handle, app_files, owned_lease)
    })
    .await
}

/// Keeps stable group operations across tickets while isolating authorities, apps and accounts.
#[cfg(not(target_arch = "wasm32"))]
async fn open_account_group_operations(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    lease: &ImLease,
    scope: &EnvelopeSyncScope,
) -> SdkResult<NativeGroupOperations> {
    let mut digest = Sha256::new();
    let issuer = sdk.auth_issuer().as_str();
    digest.update((issuer.len() as u64).to_be_bytes());
    digest.update(issuer.as_bytes());
    update_account_digest(&mut digest, scope);
    let file = format!("img-v1-{}.sqlite", hex::encode(digest.finalize()));
    let handle = sdk.runtime().clone();
    let app_files = sdk.bindings.device_gate();
    let owned_lease = lease.clone();
    let scope = scope.clone();
    open_native_app_db(sdk, namespace, lease, file, move |path| {
        NativeGroupOperations::open_app(&path, scope, handle, app_files, owned_lease)
    })
    .await
}

/// Opens one canonical native App database without racing unbind's directory cleanup.
#[cfg(not(target_arch = "wasm32"))]
async fn open_native_app_db<T: Send + 'static>(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    lease: &ImLease,
    name: String,
    open: impl FnOnce(std::path::PathBuf) -> SdkResult<T> + Send + 'static,
) -> SdkResult<T> {
    let turn = sdk.bindings.device_gate().lock_owned().await;
    lease.check()?;
    let root = sdk.storage_root().to_owned();
    let namespace = namespace.clone();
    sdk.runtime()
        .spawn_blocking(move || {
            let _turn = turn;
            let path = namespace
                .prepare_database_path(&root, &name)
                .map_err(|_| cache_open_error())?;
            open(path)
        })
        .await
        .map_err(|_| cache_open_error())?
}

/// Reuses the browser cursor across bearers for this launch and verified Wire2 account.
#[cfg(target_arch = "wasm32")]
fn open_account_storage(
    sdk: &MpSdk,
    namespace: &AppNamespace,
    slot: &ImSlot,
    scope: &EnvelopeSyncScope,
) -> SdkResult<Arc<dyn UpdatesStorage>> {
    slot.lease.check()?;
    let mut existing = slot.browser_updates.lock();
    if let Some((verified_scope, storage)) = existing.as_ref() {
        if verified_scope == scope {
            return Ok(storage.clone());
        }
    }
    let database_name = format!(
        "{}::{}::{}",
        sdk.storage_root().display(),
        namespace.im_scope(),
        account_storage_name(scope, &slot.lease.container),
    );
    let storage = UpdatesStorageFactory::create(
        &UpdatesStorageBackend::SqliteWasm { database_name },
        scope.app_id,
    )?;
    *existing = Some((scope.clone(), storage.clone()));
    Ok(storage)
}

/// Identifies a cache setup failure without exposing local paths.
#[cfg(not(target_arch = "wasm32"))]
fn cache_open_error() -> SdkError {
    SdkError::StorageError("could not open application IM storage".into())
}

/// Rechecks local authorization and acquires the current verified bearer pair per exchange.
struct BoundImExchange {
    provider: ImCredentialProvider,
    config: Arc<AppImConfig>,
    tokens: AppTokenProvider,
    signer: Arc<dyn DeviceSigner>,
    lease: ImLease,
    watches: Arc<crate::bridge::BridgeWatches>,
}

impl BoundImExchange {
    /// Obtains authorization on the first handshake and again on every renewal.
    fn next(self: &Arc<Self>) -> CredentialExchange {
        let source = self.clone();
        Box::pin(async move { source.exchange().await })
    }

    /// Exchanges credentials with the enrolled device proof and current approved OAuth scope.
    async fn exchange(&self) -> Result<ImCredentials, ImError> {
        self.lease.check().map_err(im_error)?;
        let receipt = self
            .tokens
            .current_for(MIN_ACCESS_LIFETIME)
            .await
            .map_err(im_error)?;
        self.lease.check().map_err(im_error)?;
        let signer = &self.signer;
        let outcome = self
            .provider
            .exchange(
                receipt.device_session().token(),
                Some(receipt.access_token()),
                &self.config.noise,
                |proof| async move { signer.sign(&proof).await.map_err(im_error) },
            )
            .await;
        if matches!(
            &outcome,
            Err(ImError {
                diagnostic: crate::SdkErrorKind::Api { code: 3801, .. },
                ..
            })
        ) && self.lease.check().is_ok()
        {
            self.watches.publish_im_denied();
        }
        outcome
    }
}

/// Holds one connection attempt per binding generation and launch ticket.
pub(crate) struct ImSlot {
    lease: ImLease,
    connect: Mutex<()>,
    opening: AtomicBool,
    owned: crate::lock::Mutex<Option<Arc<AppImSession>>>,
    #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
    p2p_listener: Mutex<Option<P2pListener>>,
    changed: watch::Sender<()>,
    messages: tokio::sync::broadcast::Sender<AppImMessage>,
    #[cfg(target_arch = "wasm32")]
    browser_updates: crate::lock::Mutex<Option<(EnvelopeSyncScope, Arc<dyn UpdatesStorage>)>>,
    watches: Arc<crate::bridge::BridgeWatches>,
}

impl ImSlot {
    /// Records both revocation sources independently of network state.
    pub(crate) fn new(
        app: CancellationToken,
        ticket: CancellationToken,
        expires: DateTime<Utc>,
        container: [u8; 32],
        watches: Arc<crate::bridge::BridgeWatches>,
    ) -> Self {
        Self {
            lease: ImLease::new(app, ticket, expires, container),
            connect: Mutex::new(()),
            opening: AtomicBool::new(false),
            owned: crate::lock::Mutex::new(None),
            #[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
            p2p_listener: Mutex::new(None),
            changed: watch::Sender::new(()),
            messages: messages::channel(),
            #[cfg(target_arch = "wasm32")]
            browser_updates: crate::lock::Mutex::new(None),
            watches,
        }
    }

    /// Watches meaningful changes for this container on this SDK instance.
    pub(crate) fn subscribe_readiness(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Marks an actual connection attempt and clears it even if the caller cancels.
    fn opening(&self, abort: DropGuard) -> ImOpening<'_> {
        self.opening.store(true, Ordering::Release);
        self.changed.send_replace(());
        ImOpening {
            slot: self,
            abort: Some(abort),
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
        if self.opening.load(Ordering::Acquire) {
            return (ConnectionState::Connecting, ImState::Syncing);
        }
        let owned = self.owned.lock();
        let Some(im) = owned.as_ref() else {
            return (ConnectionState::Offline, ImState::Disabled);
        };
        let Ok(runtime) = im.runtime() else {
            return (ConnectionState::Offline, ImState::Recovering);
        };
        match runtime.client().get_connection_state() {
            WireState::Authenticated if im.updates.envelope_caught_up() => {
                (ConnectionState::Online, ImState::CaughtUp)
            }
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

/// Keeps connection attempts and reader lifetime consistent when IM initialization is cancelled.
struct ImOpening<'a> {
    slot: &'a ImSlot,
    abort: Option<DropGuard>,
}

impl ImOpening<'_> {
    /// Transfers the reader to the admitted application after initialization succeeds.
    fn finish(mut self) {
        if let Some(abort) = self.abort.take() {
            abort.disarm();
        }
    }
}

impl Drop for ImOpening<'_> {
    /// Reports the settled connection state after success, error or future cancellation.
    fn drop(&mut self) {
        self.slot.opening.store(false, Ordering::Release);
        self.slot.changed.send_replace(());
    }
}

#[derive(Clone)]
pub(super) struct ImLease {
    lifetime: AppLifetime,
    container: [u8; 32],
}

impl ImLease {
    /// Keeps a read bound to its original launch, including asynchronous completion.
    async fn guard_read<T>(
        &self,
        read: impl std::future::Future<Output = SdkResult<T>>,
    ) -> SdkResult<T> {
        self.check()?;
        let result = tokio::select! {
            biased;
            () = self.ended() => Err(crate::mini_updates::launch::ticket_mismatch()),
            result = read => result,
        };
        self.check()?;
        result
    }

    /// Records the independent app binding, ticket cancellation and original deadline.
    pub(super) fn new(
        app: CancellationToken,
        ticket: CancellationToken,
        expires: DateTime<Utc>,
        container: [u8; 32],
    ) -> Self {
        Self {
            lifetime: AppLifetime::new(app, ticket, expires),
            container,
        }
    }

    /// Detects invalidation before attempting to use or renew the channel.
    pub(super) fn check(&self) -> SdkResult<()> {
        self.lifetime.check()
    }

    /// Waits for unbind, explicit ticket closure or its original deadline.
    async fn ended(&self) {
        self.lifetime.ended().await;
    }
}

/// Keeps public API codes and classifies transient OAuth transport failures for renewal.
fn im_error(error: SdkError) -> ImError {
    match error {
        SdkError {
            diagnostic: crate::SdkErrorKind::Api { code, message },
            ..
        } => SdkError::api_failure(code, message),
        SdkError {
            diagnostic: crate::SdkErrorKind::NetworkError(message),
            ..
        } => SdkError::Network(message),
        SdkError {
            diagnostic: crate::SdkErrorKind::Timeout,
            ..
        } => SdkError::Network("application IM authorization timed out".into()),
        other => SdkError::Auth(other.to_string()),
    }
}

/// Reports missing host IM settings through the platform SDK error dictionary.
pub(crate) fn surface_disabled() -> SdkError {
    SdkError::api_failure(9012, "application IM is not configured".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Completion-time closure discards both a successful view and an old server denial.
    #[tokio::test]
    async fn should_preserve_current_group_outcomes_only_under_the_original_live_lease() {
        use crate::im::group_view::{CurrentGroupView, GroupMember, GroupMemberRole};
        // given: the future is the boundary after the independently tested group decoder.
        let expected = CurrentGroupView {
            app_id: 901,
            caller_id: 7,
            conversation: im_protocol::protocol::ConversationRef {
                kind: im_protocol::protocol::ConversationKind::Chat as i32,
                id: 12,
                ..Default::default()
            },
            title: "current group".into(),
            about: String::new(),
            created_at_seconds: 0,
            revision: 0,
            member_revision: 0,
            members: vec![GroupMember {
                user_id: 7,
                role: GroupMemberRole::Creator,
                inviter_id: None,
                joined_at_seconds: None,
            }],
            self_role: GroupMemberRole::Creator,
            admin_rights: None,
            default_banned_rights: None,
        };
        for close in [None, Some(false), Some(true)] {
            for success in [true, false] {
                let app = CancellationToken::new();
                let ticket = CancellationToken::new();
                let lease = ImLease::new(
                    app.clone(),
                    ticket.clone(),
                    crate::time::utc_now() + chrono::Duration::minutes(1),
                    [0; 32],
                );
                let view = expected.clone();
                let read = async {
                    if let Some(close_app) = close {
                        if close_app {
                            app.cancel();
                        } else {
                            ticket.cancel();
                        }
                    }
                    if success {
                        Ok(view)
                    } else {
                        Err(SdkError::api_failure(404, "old denial".into()))
                    }
                };
                // when
                let result = lease.guard_read(read).await;
                // then
                match close {
                    Some(false) => assert_eq!(result.unwrap_err().error_code(), 1302),
                    Some(true) => assert_eq!(result.unwrap_err().error_code(), 9010),
                    None if success => assert_eq!(result.unwrap(), expected),
                    None => assert!(
                        matches!(result, Err(SdkError { diagnostic: crate::SdkErrorKind::Api { code: 404, message }, .. }) if message == "old denial")
                    ),
                }
            }
        }
    }

    /// Closing the original launch cancels a blocked read without waiting for the server.
    #[tokio::test]
    async fn should_cancel_a_pending_current_group_query_when_the_original_launch_ends() {
        use futures::FutureExt;
        // given / when / then
        for (close_app, code) in [(false, 1302), (true, 9010)] {
            let app = CancellationToken::new();
            let ticket = CancellationToken::new();
            let lease = ImLease::new(
                app.clone(),
                ticket.clone(),
                crate::time::utc_now() + chrono::Duration::minutes(1),
                [0; 32],
            );
            let query = lease.guard_read(std::future::pending::<SdkResult<()>>());
            tokio::pin!(query);
            assert!(query.as_mut().now_or_never().is_none());
            if close_app {
                app.cancel();
            } else {
                ticket.cancel();
            }
            let result = query
                .as_mut()
                .now_or_never()
                .expect("closed launch must cancel a blocked group read");
            assert_eq!(result.unwrap_err().error_code(), code);
        }
    }

    /// An expired original ticket must not even poll the current group network future.
    #[tokio::test]
    async fn should_refuse_a_current_group_read_before_polling_when_the_original_ticket_expired() {
        use std::cell::Cell;
        // given
        let lease = ImLease::new(
            CancellationToken::new(),
            CancellationToken::new(),
            DateTime::<Utc>::MIN_UTC,
            [0; 32],
        );
        let polled = Cell::new(false);
        let read = async {
            polled.set(true);
            Err::<(), _>(SdkError::api_failure(404, "old group".into()))
        };
        // when
        let error = lease.guard_read(read).await.unwrap_err();
        // then
        assert_eq!(error.error_code(), 1302);
        assert!(!polled.get());
    }

    /// An expired original ticket must not poll either queue even once.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_not_start_either_queue_for_an_already_expired_launch() {
        use std::cell::Cell;
        // given
        let lease = ImLease::new(
            CancellationToken::new(),
            CancellationToken::new(),
            DateTime::<Utc>::MIN_UTC,
            [0; 32],
        );
        let calls = Cell::new(0);
        let messages = async {
            calls.set(calls.get() + 1);
        };
        let groups = async {
            calls.set(calls.get() + 1);
        };
        // when
        drive_app_queues(&lease, messages, groups).await;
        // then
        assert_eq!(calls.get(), 0);
    }

    /// A waiting group cannot hold private sends, and launch closure drops both queue drivers.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn should_keep_private_sends_independent_of_groups_and_cancel_both_on_launch_closure() {
        use futures::FutureExt;
        use std::cell::Cell;
        // given
        let ticket = CancellationToken::new();
        let lease = ImLease::new(
            CancellationToken::new(),
            ticket.clone(),
            crate::time::utc_now() + chrono::Duration::minutes(1),
            [0; 32],
        );
        let sent = Cell::new(false);
        let group_polled = Cell::new(false);
        let messages_dropped = CancellationToken::new();
        let groups_dropped = CancellationToken::new();
        let message_guard = messages_dropped.clone().drop_guard();
        let group_guard = groups_dropped.clone().drop_guard();
        let messages = async {
            let _guard = message_guard;
            sent.set(true);
            std::future::pending::<()>().await;
        };
        let groups = async {
            let _guard = group_guard;
            group_polled.set(true);
            std::future::pending::<()>().await;
        };
        let queues = drive_app_queues(&lease, messages, groups);
        tokio::pin!(queues);
        // when / then
        assert!(queues.as_mut().now_or_never().is_none());
        assert!(group_polled.get());
        assert!(sent.get());
        assert!(!messages_dropped.is_cancelled());
        assert!(!groups_dropped.is_cancelled());
        ticket.cancel();
        queues.await;
        assert!(messages_dropped.is_cancelled());
        assert!(groups_dropped.is_cancelled());
    }

    /// Dropping an incomplete connection attempt cancels its reader and wakes subscribers.
    #[test]
    fn should_end_an_abandoned_opening_without_retaining_a_reader() {
        let slot = ImSlot::new(
            CancellationToken::new(),
            CancellationToken::new(),
            crate::time::utc_now() + chrono::Duration::minutes(1),
            [0; 32],
            Arc::new(crate::bridge::BridgeWatches::new(
                crate::bridge::BridgeStream::Im,
            )),
        );
        let mut changes = slot.subscribe_readiness();
        let abort = CancellationToken::new();
        let opening = slot.opening(abort.clone().drop_guard());
        assert_eq!(
            slot.readiness(),
            (ConnectionState::Connecting, ImState::Syncing)
        );
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        drop(opening);
        assert!(abort.is_cancelled());
        assert!(changes.has_changed().unwrap());
        assert_eq!(
            slot.readiness(),
            (ConnectionState::Offline, ImState::Disabled)
        );
    }
}
