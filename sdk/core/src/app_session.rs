//! Application-scoped platform sessions.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, OnceLock, Weak},
};

use mp_kernel::ids::{OpaqueToken, TokenPrefix};
use tokio::sync::{watch, Mutex as AsyncMutex};

#[cfg(any(
    feature = "file",
    feature = "store",
    feature = "im",
    feature = "request"
))]
use crate::SdkModule;
use crate::{
    mini_updates::launch::ticket_mismatch,
    readiness::{AccountState, ReadinessVector},
    AppNamespace, HostIdentity, MpSdk, SdkError, SdkResult,
};

mod track;
pub use track::TrackClient;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
mod composition;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub use composition::ComposeVideoOptions;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
mod media;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub use media::{CompressImageOptions, CompressedImage, MediaClient, MediaImageFormat};
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub(crate) mod video;
#[cfg(all(feature = "media", not(target_arch = "wasm32")))]
pub use video::{
    AppVideoTask, CompressVideoOptions, TranscodeVideoOptions, VideoAudioCodec, VideoCodec,
    VideoContainer, VideoQuality,
};
#[cfg(all(feature = "file", not(target_arch = "wasm32")))]
mod virtual_files;
#[cfg(all(feature = "file", not(target_arch = "wasm32")))]
pub use virtual_files::VirtualPathResolver;

/// Indicates why the host should refresh its cached mapped credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostTokenRefreshReason {
    /// Auth rejected the mapped device binding with code 3414.
    Rejected,
}

/// Trusted host port for cached mapped account credentials and refresh notifications.
pub trait HostUserTokenProvider: Send + Sync {
    /// Returns the current cached host token without performing network or UI work.
    fn current_token(&self) -> Option<String> {
        None
    }

    /// Reads the in-memory token, allowing a binding to cross its foreign event loop.
    fn read_cached_token(&self) -> futures::future::BoxFuture<'_, Option<String>> {
        Box::pin(std::future::ready(self.current_token()))
    }

    /// Notifies the host to start an asynchronous refresh.
    fn request_refresh(&self, reason: HostTokenRefreshReason);
}

/// Authority supplied by the host when binding an admitted mini-app.
#[derive(Clone, Copy)]
pub struct BindOptions<'a> {
    /// The ticket returned for the current container.
    pub launch_ticket: &'a str,
    /// Explicit host credential. Mapped hosts may supply it through their configured port.
    pub host_user_token: Option<&'a str>,
}

/// A bound application handle scoped to a platform SDK instance.
#[derive(Clone)]
pub struct AppSession {
    sdk: Weak<MpSdk>,
    namespace: AppNamespace,
    epoch: u64,
    ticket: [u8; 32],
}

impl fmt::Debug for AppSession {
    /// Report the application's public identity and binding generation.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppSession")
            .field("namespace", &self.namespace)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl AppSession {
    /// Watches readiness changes for this bound launch ticket.
    pub fn subscribe_readiness(&self) -> SdkResult<crate::readiness::ReadinessSubscription> {
        let sdk = self.sdk.upgrade().ok_or_else(inactive_session)?;
        let host = sdk.subscribe_readiness();
        let lifetime = self.lifetime(&sdk)?;
        let initial = self.readiness()?;
        #[cfg(feature = "im")]
        let im = if sdk.app_im.is_some()
            && initial
                .capabilities
                .iter()
                .any(|value| matches!(value.as_str(), "im" | "im.session"))
        {
            Some(
                sdk.bindings
                    .im_slot(self, lifetime.ticket.clone(), lifetime.expires)?
                    .subscribe_readiness(),
            )
        } else {
            None
        };
        #[cfg(not(feature = "im"))]
        let im = None;
        lifetime.check()?;
        Ok(crate::readiness::ReadinessSubscription::new(
            self.clone(),
            lifetime,
            host,
            im,
            initial,
        ))
    }

    /// Resolves revocation and expiry for this exact application launch.
    pub(crate) fn lifetime(&self, sdk: &MpSdk) -> SdkResult<AppLifetime> {
        let binding = sdk.bindings.binding_lifetime(self)?;
        let (ticket, expires) = sdk
            .tickets
            .lifetime(&self.ticket, self.namespace.app_id())?;
        let lifetime = AppLifetime::new(binding, ticket, expires);
        lifetime.check()?;
        Ok(lifetime)
    }

    /// The canonical application namespace.
    pub fn namespace(&self) -> &AppNamespace {
        &self.namespace
    }

    /// The binding generation for this application handle.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Opens the Store facade of the current launch and binding generation.
    #[cfg(feature = "store")]
    pub fn store(&self) -> SdkResult<crate::app_store::StoreClient> {
        let sdk = self.require_capability("store")?;
        let cloud = sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |policy| {
                policy
                    .scopes
                    .iter()
                    .any(|scope| scope == crate::app_store::SYNC_SCOPE)
            },
        )?;
        let account = cloud.then(|| self.bound_account(&sdk)).transpose()?;
        Ok(crate::app_store::StoreClient::new(
            self.clone(),
            account.as_deref(),
            sdk.store_limit_bytes,
        ))
    }

    /// Rechecks a module's capability against the exact approved launch.
    #[cfg(any(feature = "file", feature = "store"))]
    pub(crate) fn require_capability(&self, capability: &'static str) -> SdkResult<Arc<MpSdk>> {
        self.require_capability_for_generation(capability, false)
    }

    /// Rejects writes from a generation that was replaced while the SDK remained open.
    #[cfg(feature = "store")]
    pub(crate) fn require_store_write(&self) -> SdkResult<Arc<MpSdk>> {
        self.require_capability_for_generation("store", true)
    }

    /// Authorizes a capability for the current generation of the bound application.
    #[cfg(any(feature = "file", feature = "store"))]
    fn require_capability_for_generation(
        &self,
        capability: &'static str,
        store_write: bool,
    ) -> SdkResult<Arc<MpSdk>> {
        let sdk = self.sdk.upgrade().ok_or_else(inactive_session)?;
        sdk.ensure_open()?;
        sdk.bindings
            .bound_user(&self.namespace, self.epoch, store_write)?;
        let approved = sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |policy| {
                policy
                    .capabilities
                    .iter()
                    .any(|approved| approved == capability)
            },
        )?;
        if let Some(module) = SdkModule::named(capability) {
            sdk.modules().require(module)?;
        }
        if !approved {
            return Err(crate::SdkError::api_failure(
                3004,
                format!("{capability} capability not approved for this launch"),
            ));
        }
        Ok(sdk)
    }

    /// Read the public account reference from the current binding.
    pub fn user_ref(&self) -> SdkResult<String> {
        let sdk = self.sdk.upgrade().ok_or_else(inactive_session)?;
        let user = sdk.bindings.user(&self.namespace, self.epoch)?;
        self.verify_ticket(&sdk)?;
        Ok(user)
    }

    /// Report the host readiness axes together with this ticket's app capabilities.
    pub fn readiness(&self) -> SdkResult<ReadinessVector> {
        let sdk = self.sdk.upgrade().ok_or_else(inactive_session)?;
        sdk.bindings.user(&self.namespace, self.epoch)?;
        let capabilities = sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |policy| policy.capabilities.clone(),
        )?;
        let readiness = ReadinessVector {
            #[cfg(feature = "store")]
            store: if sdk.modules().contains(SdkModule::Store)
                && capabilities.iter().any(|capability| capability == "store")
            {
                crate::readiness::StoreState::Ready
            } else {
                crate::readiness::StoreState::Disabled
            },
            capabilities,
            ..sdk.readiness()
        };
        #[cfg(feature = "im")]
        let readiness = sdk.bindings.apply_im_readiness(self, readiness)?;
        Ok(readiness)
    }

    /// Verify that the container is still allowed to use the bound application.
    fn verify_ticket(&self, sdk: &MpSdk) -> SdkResult<()> {
        sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |_| (),
        )
    }

    /// Rechecks the current binding and the ticket's scope approval before using OAuth.
    pub(crate) fn oauth_context(&self, scopes: &[String]) -> SdkResult<(Arc<MpSdk>, String)> {
        let sdk = self.sdk.upgrade().ok_or_else(inactive_session)?;
        let user = self.bound_account(&sdk)?;
        let approved = sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |policy| {
                scopes
                    .iter()
                    .all(|scope| scope == "openid" || policy.scopes.contains(scope))
            },
        )?;
        if !approved {
            return Err(crate::SdkError::api_failure(
                3412,
                "application scope not approved for this launch".into(),
            ));
        }
        Ok((sdk, user))
    }

    /// Checks the account generation independently of the lifetime of this container's ticket.
    pub(crate) fn bound_account(&self, sdk: &MpSdk) -> SdkResult<String> {
        sdk.bindings.user(&self.namespace, self.epoch)
    }

    /// Completes a confirmed revocation's durable cleanup while holding the OAuth gate exclusively.
    pub(crate) async fn finish_oauth_cleanup(
        &self,
        sdk: &MpSdk,
        pending: &mut bool,
    ) -> SdkResult<()> {
        if *pending {
            if let Some(vault) = &sdk.credential_vault {
                vault.clear_revoked_app(sdk, self).await?;
            }
            *pending = false;
        }
        Ok(())
    }

    /// Delivers a confirmed OAuth revocation to the requesting launch generation.
    pub(crate) fn publish_auth_revocation(&self, sdk: &MpSdk) {
        if let Ok(watches) = sdk
            .tickets
            .authorization_watches(&self.ticket, self.namespace.app_id())
        {
            watches.publish_auth_revocation(self.epoch);
        }
    }

    /// Executes a developer HTTP request under this launch ticket's network policy.
    ///
    /// Supply the approved OAuth scopes for a bearer request, or `None` for anonymous HTTP.
    /// A failed transport completes the call immediately. The SDK does not persist it.
    #[cfg(feature = "request")]
    pub async fn trusted_request(
        &self,
        request: crate::trusted_request::TrustedRequest,
        token_scopes: Option<&[&str]>,
    ) -> SdkResult<crate::trusted_request::TrustedResponse> {
        let (sdk, _) = self.oauth_context(&[])?;
        sdk.modules().require(SdkModule::Request)?;
        let request = sdk.tickets.with_digest(
            &self.ticket,
            self.namespace.app_id(),
            crate::time::utc_now(),
            |policy| {
                if !policy
                    .capabilities
                    .iter()
                    .any(|capability| capability == "request")
                {
                    return Err(crate::SdkError::api_failure(
                        3004,
                        "request capability not approved for this launch".into(),
                    ));
                }
                request.prepare(&policy.allowed_domains.request)
            },
        )??;
        let binding = sdk.bindings.binding_lifetime(self)?;
        let (ticket, expires) = sdk
            .tickets
            .lifetime(&self.ticket, self.namespace.app_id())?;
        let lifetime = AppLifetime::new(binding, ticket, expires);
        lifetime.check()?;
        let provider = token_scopes
            .map(|scopes| self.token_provider(scopes))
            .transpose()?;
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = sdk.runtime().clone();
        let operation = async move {
            let timeout = request.timeout;
            let send = request.execute(&sdk.developer_http, provider);
            tokio::select! {
                biased;
                () = lifetime.ended() => {
                    lifetime.check()?;
                    Err(inactive_session())
                }
                result = crate::time::timeout(timeout, send) => {
                    lifetime.check()?;
                    result.map_err(|_| crate::trusted_request::timeout_error())?
                }
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let result = tokio_util::task::AbortOnDropHandle::new(runtime.spawn(operation))
            .await
            .map_err(|_| inactive_session())?;
        #[cfg(target_arch = "wasm32")]
        let result = operation.await;
        result.map_err(crate::trusted_request::map_platform_failure)
    }

    /// Gets a single Wire2 slot for this account generation and admitted container.
    #[cfg(feature = "im")]
    pub(crate) fn im_context(
        &self,
    ) -> SdkResult<(Arc<MpSdk>, Arc<crate::im::app_runtime::ImSlot>)> {
        let (sdk, _) = self.oauth_context(&[])?;
        sdk.modules().require(SdkModule::Im)?;
        if sdk.app_im.is_none() {
            return Err(crate::SdkError::api_failure(
                9012,
                "application IM is not configured".into(),
            ));
        }
        let (ticket, expires) = sdk
            .tickets
            .im_ticket(&self.ticket, self.namespace.app_id())?;
        let slot = sdk.bindings.im_slot(self, ticket, expires)?;
        Ok((sdk, slot))
    }
}

/// Revocation and expiry shared by work tied to the same bound container.
#[derive(Clone)]
pub(crate) struct AppLifetime {
    binding: tokio_util::sync::CancellationToken,
    ticket: tokio_util::sync::CancellationToken,
    expires: chrono::DateTime<chrono::Utc>,
}

impl AppLifetime {
    /// Records the binding's revocation, ticket closure and deadline independently.
    pub(crate) fn new(
        binding: tokio_util::sync::CancellationToken,
        ticket: tokio_util::sync::CancellationToken,
        expires: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        Self {
            binding,
            ticket,
            expires,
        }
    }

    /// Rejects stale handles with the corresponding binding or ticket error.
    pub(crate) fn check(&self) -> SdkResult<()> {
        if self.binding.is_cancelled() {
            return Err(inactive_session());
        }
        if self.ticket.is_cancelled() || self.expires <= crate::time::utc_now() {
            return Err(crate::mini_updates::launch::ticket_mismatch());
        }
        Ok(())
    }

    /// Wakes immediately when the app unbinds, the ticket closes or its lifetime expires.
    pub(crate) async fn ended(&self) {
        let expiry = async {
            loop {
                let remaining = (self.expires - crate::time::utc_now())
                    .to_std()
                    .unwrap_or_default();
                if remaining.is_zero() {
                    return;
                }
                crate::time::sleep(remaining).await;
            }
        };
        tokio::select! {
            () = self.binding.cancelled() => {},
            () = self.ticket.cancelled() => {},
            () = expiry => {},
        }
    }
}

#[derive(Default)]
pub(crate) struct ApplicationBindings {
    state: Mutex<BindingState>,
    auth_changes: watch::Sender<()>,
    #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
    store_backend: crate::app_store::AppStoreBackend,
    // A device cannot publish two platform account changes simultaneously.
    device_gate: Arc<AsyncMutex<()>>,
}

#[derive(Default)]
struct BindingState {
    closed: bool,
    account: Option<String>,
    next_epoch: u64,
    epochs: HashMap<AppNamespace, BoundApp>,
    flights: HashMap<BindKey, Weak<BindFlight>>,
    #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
    memory_stores: HashMap<AppNamespace, Arc<crate::app_store::StoreSlot>>,
}

struct BoundApp {
    epoch: u64,
    tokens: HashMap<Vec<String>, Arc<crate::app_token::TokenSlot>>,
    oauth_cleanup: Arc<tokio::sync::RwLock<bool>>,
    closed: tokio_util::sync::CancellationToken,
    containers: HashMap<[u8; 32], BoundContainer>,
    #[cfg(feature = "store")]
    store: Arc<crate::app_store::StoreSlot>,
    #[cfg(feature = "im")]
    im: HashMap<[u8; 32], Arc<crate::im::app_runtime::ImSlot>>,
}

/// Records which launch ticket actually bound to an account in this generation.
struct BoundContainer {
    ticket: tokio_util::sync::CancellationToken,
    expires: chrono::DateTime<chrono::Utc>,
    watches: Arc<crate::bridge::BridgeWatches>,
    file_watches: OnceLock<Arc<crate::bridge::BridgeWatches>>,
    media_watches: OnceLock<Arc<crate::bridge::BridgeWatches>>,
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    video_tasks: Arc<video::VideoTasks>,
    p2p_watches: OnceLock<Arc<crate::bridge::BridgeWatches>>,
    #[cfg(feature = "request")]
    requests: Arc<crate::bridge::request::RequestTasks>,
    #[cfg(feature = "im")]
    im_watches: Arc<crate::bridge::BridgeWatches>,
}

impl Drop for BoundApp {
    /// Ends the application's active work when the account switches or the app unbinds.
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct BindKey {
    app: AppNamespace,
    ticket: [u8; 32],
    host_user: Option<[u8; 32]>,
}

#[derive(Default)]
struct BindFlight {
    result: watch::Sender<Option<SdkResult<AppSession>>>,
}

struct BindLeader<'a> {
    registry: &'a ApplicationBindings,
    key: BindKey,
    flight: Arc<BindFlight>,
}

impl BindLeader<'_> {
    /// Complete the flight with the same success or error for every caller.
    fn finish(self, outcome: SdkResult<AppSession>) -> SdkResult<AppSession> {
        self.flight.result.send_replace(Some(outcome.clone()));
        outcome
    }
}

impl Drop for BindLeader<'_> {
    /// Release waiters even if the initiating host future was cancelled.
    fn drop(&mut self) {
        if self.flight.result.borrow().is_none() {
            self.flight
                .result
                .send_replace(Some(Err(crate::SdkError::operation_cancelled())));
        }
        if let Ok(mut state) = self.registry.state.lock() {
            state.flights.remove(&self.key);
        }
    }
}

impl ApplicationBindings {
    /// Configures the native application Store before any binding is established.
    #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
    pub(crate) fn with_store_backend(store_backend: crate::app_store::AppStoreBackend) -> Self {
        Self {
            store_backend,
            ..Self::default()
        }
    }

    /// Returns the native Store mode used by this SDK instance.
    #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
    pub(crate) fn store_backend(&self) -> crate::app_store::AppStoreBackend {
        self.store_backend
    }

    /// Enqueues account transitions before the latest readiness snapshot wakes consumers.
    pub(crate) fn publish_bridge_account_state(&self, account: AccountState) {
        let Ok(state) = self.state.lock() else {
            return;
        };
        for binding in state.epochs.values() {
            for container in binding.containers.values() {
                container.watches.publish_account(account);
            }
        }
    }

    /// Wakes the auth streams without broadcasting any account or credential data.
    pub(crate) fn notify_auth_changes(&self) {
        self.auth_changes.send_replace(());
    }

    /// Watches invalidations of ticket-scoped authorization snapshots.
    pub(crate) fn subscribe_auth_changes(&self) -> watch::Receiver<()> {
        self.auth_changes.subscribe()
    }

    /// Projects active SDK receipts only for the current app and exact bound ticket.
    pub(crate) fn bridge_auth_snapshot(
        &self,
        namespace: &AppNamespace,
        ticket: &[u8; 32],
        approved: &[String],
    ) -> SdkResult<(Option<u64>, Vec<String>, Option<std::time::Duration>)> {
        use std::collections::BTreeSet;
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        let Some(binding) = state
            .epochs
            .get(namespace)
            .filter(|binding| binding.containers.contains_key(ticket))
        else {
            return Ok((None, Vec::new(), None));
        };
        let mut scopes = BTreeSet::new();
        let mut expiry = None;
        for (granted, slot) in &binding.tokens {
            let Some(remaining) = slot.active_for() else {
                continue;
            };
            let before = scopes.len();
            scopes.extend(
                granted
                    .iter()
                    .filter(|scope| scope.as_str() == "openid" || approved.contains(scope))
                    .cloned(),
            );
            if scopes.len() != before {
                expiry = Some(std::cmp::min(expiry.unwrap_or(remaining), remaining));
            }
        }
        Ok((Some(binding.epoch), scopes.into_iter().collect(), expiry))
    }

    /// Shares the gate for mutations that depend on the current device binding.
    pub(crate) fn device_gate(&self) -> Arc<AsyncMutex<()>> {
        self.device_gate.clone()
    }

    /// Gets the Store slot after checking the live binding generation.
    #[cfg(feature = "store")]
    pub(crate) fn store_slot(
        &self,
        session: &AppSession,
    ) -> SdkResult<Arc<crate::app_store::StoreSlot>> {
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .ok_or_else(inactive_session)?;
        #[cfg(not(target_arch = "wasm32"))]
        if self.store_backend == crate::app_store::AppStoreBackend::Memory {
            let mut state = state;
            return Ok(state
                .memory_stores
                .entry(session.namespace.clone())
                .or_default()
                .clone());
        }
        Ok(binding.store.clone())
    }

    /// Start a new account operation or subscribe to an identical in-flight request.
    fn enter(&self, key: BindKey) -> SdkResult<(Arc<BindFlight>, Option<BindLeader<'_>>)> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        if state.closed {
            return Err(crate::SdkError::not_initialized());
        }
        if let Some(existing) = state.flights.get(&key).and_then(Weak::upgrade) {
            return Ok((existing, None));
        }
        let flight = Arc::new(BindFlight::default());
        state.flights.insert(key.clone(), Arc::downgrade(&flight));
        Ok((
            flight.clone(),
            Some(BindLeader {
                registry: self,
                key,
                flight,
            }),
        ))
    }

    /// Allocate an app epoch and invalidate other bindings if the device switched accounts.
    fn publish(
        &self,
        app: &AppNamespace,
        account: &str,
        digest: [u8; 32],
        ticket: tokio_util::sync::CancellationToken,
        expires: chrono::DateTime<chrono::Utc>,
    ) -> SdkResult<u64> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        if state.closed {
            return Err(crate::SdkError::not_initialized());
        }
        if state.account.as_deref() != Some(account) {
            state.epochs.clear();
            state.account = Some(account.to_owned());
        }
        if !state.epochs.contains_key(app) {
            let epoch = state
                .next_epoch
                .checked_add(1)
                .ok_or_else(registry_unavailable)?;
            state.next_epoch = epoch;
            state.epochs.insert(
                app.clone(),
                BoundApp {
                    epoch,
                    tokens: HashMap::new(),
                    oauth_cleanup: Default::default(),
                    closed: Default::default(),
                    containers: HashMap::new(),
                    #[cfg(feature = "store")]
                    store: Default::default(),
                    #[cfg(feature = "im")]
                    im: HashMap::new(),
                },
            );
        }
        let binding = state.epochs.get_mut(app).ok_or_else(registry_unavailable)?;
        let now = crate::time::utc_now();
        binding
            .containers
            .retain(|_, container| !container.ticket.is_cancelled() && container.expires > now);
        binding
            .containers
            .entry(digest)
            .or_insert_with(|| BoundContainer {
                ticket,
                expires,
                watches: Arc::new(crate::bridge::BridgeWatches::new(
                    crate::bridge::BridgeStream::Update,
                )),
                file_watches: OnceLock::new(),
                media_watches: OnceLock::new(),
                #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
                video_tasks: Default::default(),
                p2p_watches: OnceLock::new(),
                #[cfg(feature = "request")]
                requests: Default::default(),
                #[cfg(feature = "im")]
                im_watches: Arc::new(crate::bridge::BridgeWatches::new(
                    crate::bridge::BridgeStream::Im,
                )),
            });
        Ok(binding.epoch)
    }

    /// Releases bridge registrations when the SDK revokes one container ticket.
    pub(crate) fn close_container(
        &self,
        namespace: &AppNamespace,
        ticket: &[u8; 32],
    ) -> SdkResult<()> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        if let Some(app) = state.epochs.get_mut(namespace) {
            app.containers.remove(ticket);
        }
        Ok(())
    }

    /// Observes revocation of only this binding generation.
    fn binding_lifetime(
        &self,
        session: &AppSession,
    ) -> SdkResult<tokio_util::sync::CancellationToken> {
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        state
            .epochs
            .get(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .map(|binding| binding.closed.clone())
            .ok_or_else(inactive_session)
    }

    /// Return the bound user only if this application's generation is current.
    fn user(&self, app: &AppNamespace, epoch: u64) -> SdkResult<String> {
        self.bound_user(app, epoch, false)
    }

    /// Looks up the account under the same lock that observes the binding generation.
    fn bound_user(&self, app: &AppNamespace, epoch: u64, store_write: bool) -> SdkResult<String> {
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state.epochs.get(app).ok_or_else(inactive_session)?;
        if store_write && binding.epoch > epoch {
            return Err(crate::SdkError::api_failure(
                9022,
                "store writer belongs to a previous application binding".into(),
            ));
        }
        if binding.epoch != epoch {
            return Err(inactive_session());
        }
        state.account.clone().ok_or_else(inactive_session)
    }

    /// Share one token slot for the same application generation and scope set.
    pub(crate) fn token_slot(
        &self,
        session: &AppSession,
        scopes: Vec<String>,
    ) -> SdkResult<Weak<crate::app_token::TokenSlot>> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get_mut(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .ok_or_else(inactive_session)?;
        Ok(Arc::downgrade(binding.tokens.entry(scopes).or_default()))
    }

    /// Shares the grant and revocation gate across all launches of this application.
    pub(crate) fn oauth_gate(
        &self,
        session: &AppSession,
    ) -> SdkResult<Arc<tokio::sync::RwLock<bool>>> {
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        state
            .epochs
            .get(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .map(|binding| binding.oauth_cleanup.clone())
            .ok_or_else(inactive_session)
    }

    /// Retires the in-memory grants for the current binding without closing its launch tickets.
    pub(crate) fn clear_oauth_tokens(&self, session: &AppSession) -> SdkResult<()> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get_mut(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .ok_or_else(inactive_session)?;
        binding.tokens.clear();
        drop(state);
        self.notify_auth_changes();
        Ok(())
    }

    /// Reuses one slot per live launch ticket and prunes expired containers.
    #[cfg(feature = "im")]
    fn im_slot(
        &self,
        session: &AppSession,
        ticket: tokio_util::sync::CancellationToken,
        expires: chrono::DateTime<chrono::Utc>,
    ) -> SdkResult<Arc<crate::im::app_runtime::ImSlot>> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get_mut(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .ok_or_else(inactive_session)?;
        binding.im.retain(|_, slot| slot.is_admitted());
        let lifetime = binding.closed.clone();
        let container = binding
            .containers
            .get(&session.ticket)
            .ok_or_else(inactive_session)?;
        Ok(binding
            .im
            .entry(session.ticket)
            .or_insert_with(|| {
                Arc::new(crate::im::app_runtime::ImSlot::new(
                    lifetime,
                    ticket,
                    expires,
                    session.ticket,
                    container.im_watches.clone(),
                ))
            })
            .clone())
    }

    /// Reports the connection associated with the requested container.
    #[cfg(feature = "im")]
    fn apply_im_readiness(
        &self,
        session: &AppSession,
        mut value: ReadinessVector,
    ) -> SdkResult<ReadinessVector> {
        let state = self.state.lock().map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get(&session.namespace)
            .filter(|binding| binding.epoch == session.epoch)
            .ok_or_else(inactive_session)?;
        if let Some(slot) = binding.im.get(&session.ticket) {
            (value.connection, value.im) = slot.readiness();
        }
        Ok(value)
    }

    /// Invalidates every application binding and its cached OAuth token slots.
    pub(crate) fn clear_account(&self) -> SdkResult<bool> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        state.epochs.clear();
        Ok(state.account.take().is_some())
    }

    /// Records a verified host refresh only when it matches the existing principal.
    fn accept_host_refresh(&self, user_ref: &str) -> SdkResult<bool> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        if state.closed {
            return Err(crate::SdkError::not_initialized());
        }
        match state.account.as_deref() {
            Some(current) => Ok(current == user_ref),
            None => {
                state.account = Some(user_ref.to_owned());
                Ok(true)
            }
        }
    }

    /// Invalidates all bindings and prevents an in-flight account operation from republishing them.
    pub(crate) fn close(&self) -> SdkResult<()> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        state.closed = true;
        state.epochs.clear();
        #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
        state.memory_stores.clear();
        state.account = None;
        Ok(())
    }

    /// Remove exactly the requested application; report whether the account still has bindings.
    fn remove(&self, app: &AppNamespace, keep_data: bool) -> SdkResult<bool> {
        let mut state = self.state.lock().map_err(|_| registry_unavailable())?;
        state.epochs.remove(app);
        #[cfg(all(feature = "store", not(target_arch = "wasm32")))]
        if !keep_data {
            state.memory_stores.remove(app);
        }
        #[cfg(not(all(feature = "store", not(target_arch = "wasm32"))))]
        let _ = keep_data;
        if state.epochs.is_empty() {
            state.account = None;
        }
        Ok(state.account.is_some())
    }
}

struct PendingAccount<'a> {
    sdk: &'a MpSdk,
    failed_state: Option<AccountState>,
    keep_account_on_reauth: bool,
}

impl PendingAccount<'_> {
    /// Publish successful authentication without invalidating the new generation.
    fn authenticated(mut self) {
        self.failed_state = None;
        self.sdk.set_account_state(AccountState::Authenticated);
    }
}

impl Drop for PendingAccount<'_> {
    /// Reject stale account handles when device renewal fails or is abandoned.
    fn drop(&mut self) {
        if let Some(account) = self.failed_state {
            if let Ok(mut state) = self.sdk.bindings.state.lock() {
                if account != AccountState::ReauthRequired || !self.keep_account_on_reauth {
                    state.account = None;
                }
                state.epochs.clear();
            }
            self.sdk.set_account_state(account);
        }
    }
}

impl MpSdk {
    /// Resolves the application session bound to this exact bridge ticket.
    pub(crate) fn bound_bridge_session(
        self: &Arc<Self>,
        namespace: &AppNamespace,
        ticket: [u8; 32],
    ) -> SdkResult<AppSession> {
        self.with_bound_bridge_container(namespace, ticket, |session, _| Ok(session))
    }

    /// Returns the task table for this precise bound launch, without adopting another generation.
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    pub(crate) fn video_tasks(
        self: &Arc<Self>,
        session: &AppSession,
    ) -> SdkResult<Arc<video::VideoTasks>> {
        self.with_bound_bridge_container(
            &session.namespace,
            session.ticket,
            |current, container| {
                if current.epoch != session.epoch {
                    return Err(inactive_session());
                }
                Ok(container.video_tasks.clone())
            },
        )
    }

    /// Resolves a bridge call to the exact container that completed account binding.
    pub(crate) fn bound_bridge_container(
        self: &Arc<Self>,
        namespace: &AppNamespace,
        ticket: [u8; 32],
        stream: crate::bridge::BridgeStream,
    ) -> SdkResult<(AppSession, Arc<crate::bridge::BridgeWatches>)> {
        self.with_bound_bridge_container(namespace, ticket, |session, container| {
            let watches = match stream {
                crate::bridge::BridgeStream::Auth => return Err(bridge_account_not_bound()),
                crate::bridge::BridgeStream::Update => {
                    return Ok((session, container.watches.clone()))
                }
                crate::bridge::BridgeStream::File => &container.file_watches,
                crate::bridge::BridgeStream::Media => &container.media_watches,
                crate::bridge::BridgeStream::P2p => &container.p2p_watches,
                #[cfg(feature = "im")]
                crate::bridge::BridgeStream::Im => {
                    return Ok((session, container.im_watches.clone()))
                }
            };
            let watches =
                watches.get_or_init(|| Arc::new(crate::bridge::BridgeWatches::new(stream)));
            Ok((session, watches.clone()))
        })
    }

    /// Resolves the application and active request tasks for the exact bridge ticket.
    #[cfg(feature = "request")]
    pub(crate) fn bound_bridge_request(
        self: &Arc<Self>,
        namespace: &AppNamespace,
        ticket: [u8; 32],
    ) -> SdkResult<(AppSession, Arc<crate::bridge::request::RequestTasks>)> {
        self.with_bound_bridge_container(namespace, ticket, |session, container| {
            Ok((session, container.requests.clone()))
        })
    }

    /// Authorizes bridge work against a live, already-bound container.
    fn with_bound_bridge_container<T>(
        self: &Arc<Self>,
        namespace: &AppNamespace,
        ticket: [u8; 32],
        resolved: impl FnOnce(AppSession, &BoundContainer) -> SdkResult<T>,
    ) -> SdkResult<T> {
        let state = self
            .bindings
            .state
            .lock()
            .map_err(|_| registry_unavailable())?;
        let binding = state
            .epochs
            .get(namespace)
            .ok_or_else(bridge_account_not_bound)?;
        let container = binding
            .containers
            .get(&ticket)
            .ok_or_else(bridge_account_not_bound)?;
        let lifetime = AppLifetime::new(
            binding.closed.clone(),
            container.ticket.clone(),
            container.expires,
        );
        lifetime.check()?;
        resolved(
            AppSession {
                sdk: Arc::downgrade(self),
                namespace: namespace.clone(),
                epoch: binding.epoch,
                ticket,
            },
            container,
        )
    }

    /// Establish a session for the canonical app admitted by the launch ticket.
    pub async fn bind_app(
        self: &Arc<Self>,
        app_id: &str,
        options: BindOptions<'_>,
    ) -> SdkResult<AppSession> {
        let binding = self.bind_app_session(app_id, options);
        #[cfg(not(target_arch = "wasm32"))]
        let binding = self.trace_app(app_id, binding);
        binding.await
    }

    /// Admits a launch ticket and coalesces concurrent account bindings.
    async fn bind_app_session(
        self: &Arc<Self>,
        app_id: &str,
        options: BindOptions<'_>,
    ) -> SdkResult<AppSession> {
        self.ensure_open()?;
        let namespace = AppNamespace::new(app_id)?;
        self.verify_launch_ticket(options.launch_ticket, app_id)?;
        if self.identity == HostIdentity::Native && options.host_user_token.is_some() {
            return Err(SdkError::ConfigurationError(
                "native account does not accept a mapped host token".into(),
            ));
        }
        let ticket = OpaqueToken::presented_hash(TokenPrefix::LaunchTicket, options.launch_ticket)
            .ok_or_else(ticket_mismatch)?;
        let cached = match (&self.host_user_token_provider, options.host_user_token) {
            (Some(provider), None) => Some(zeroize::Zeroizing::new(
                provider
                    .read_cached_token()
                    .await
                    .ok_or_else(bridge_account_not_bound)?,
            )),
            _ => None,
        };
        let host_user_token = options
            .host_user_token
            .or(cached.as_deref().map(String::as_str));
        let host_user = host_user_token
            .map(|token| {
                OpaqueToken::presented_hash(TokenPrefix::HostUser, token)
                    .ok_or_else(|| SdkError::AuthenticationError("invalid host user token".into()))
            })
            .transpose()?;
        let (flight, leader) = self.bindings.enter(BindKey {
            app: namespace.clone(),
            ticket,
            host_user,
        })?;
        if let Some(leader) = leader {
            let result = self.bind_once(namespace, ticket, host_user_token).await;
            if host_user.is_some()
                && result
                    .as_ref()
                    .is_err_and(|error| error.error_code() == 3414)
            {
                self.request_host_token_refresh();
            }
            return leader.finish(result);
        }
        let mut result = flight.result.subscribe();
        let completed = result
            .wait_for(Option::is_some)
            .await
            .map_err(|_| registry_unavailable())?;
        completed.clone().ok_or_else(registry_unavailable)?
    }

    /// Notifies the configured host after the device operation has released its lock.
    pub(crate) fn request_host_token_refresh(&self) {
        if let Some(provider) = &self.host_user_token_provider {
            tracing::debug!("requesting refresh of a rejected mapped host binding");
            provider.request_refresh(HostTokenRefreshReason::Rejected);
        }
    }

    /// Perform the platform device proof and record the resulting binding once.
    async fn bind_once(
        self: &Arc<Self>,
        namespace: AppNamespace,
        ticket: [u8; 32],
        host_user_token: Option<&str>,
    ) -> SdkResult<AppSession> {
        let _turn = self.bindings.device_gate.lock().await;
        let verify = || {
            self.tickets
                .with_digest(&ticket, namespace.app_id(), crate::time::utc_now(), |_| ())
        };
        verify()?;
        let device = self.device_sessions()?;
        let reauth = self.readiness.borrow().account == AccountState::ReauthRequired;
        if !reauth {
            self.set_account_state(AccountState::Binding);
        }
        let mut pending = PendingAccount {
            sdk: self,
            failed_state: Some(if reauth {
                AccountState::ReauthRequired
            } else {
                AccountState::Unbound
            }),
            keep_account_on_reauth: false,
        };
        let authenticated = match device.current(host_user_token).await {
            Ok(session) => session,
            Err(error) => {
                if error.error_code() == 3414 {
                    pending.failed_state = Some(AccountState::ReauthRequired);
                }
                return Err(error);
            }
        };
        let account = authenticated.user_ref().ok_or_else(|| {
            crate::SdkError::api_failure(9011, "platform account not bound".into())
        })?;
        let _credential_turn = match &self.credential_vault {
            Some(vault) => Some(vault.lock_account(self, account).await?),
            None => None,
        };
        let (closed, expires) = self.tickets.lifetime(&ticket, namespace.app_id())?;
        let epoch = self
            .bindings
            .publish(&namespace, account, ticket, closed, expires)?;
        pending.authenticated();
        tracing::debug!(epoch, "platform application session bound");
        Ok(AppSession {
            sdk: Arc::downgrade(self),
            namespace,
            epoch,
            ticket,
        })
    }

    /// Exchanges a refreshed host token for a device session for the current mapped account.
    ///
    /// An account change retires the old launches and requires a fresh bind.
    pub async fn update_host_user_token(&self, token: String) -> SdkResult<()> {
        let token = zeroize::Zeroizing::new(token);
        let _turn = self.bindings.device_gate.lock().await;
        self.ensure_open()?;
        if self.identity == HostIdentity::Native {
            return Err(SdkError::ConfigurationError(
                "native account does not accept a mapped host token".into(),
            ));
        }
        if !matches!(
            self.readiness.borrow().account,
            AccountState::Authenticated | AccountState::ReauthRequired
        ) {
            return Err(bridge_account_not_bound());
        }
        OpaqueToken::presented_hash(TokenPrefix::HostUser, &token)
            .ok_or_else(|| SdkError::AuthenticationError("invalid host user token".into()))?;
        let device = self.device_sessions()?;
        let mut pending = PendingAccount {
            sdk: self,
            failed_state: Some(AccountState::ReauthRequired),
            keep_account_on_reauth: true,
        };
        let receipt = device.current(Some(&token)).await?;
        let user_ref = receipt.user_ref().ok_or_else(bridge_account_not_bound)?;
        if !self.bindings.accept_host_refresh(user_ref)? {
            pending.failed_state = Some(AccountState::Unbound);
            drop(pending);
            drop(device.take_session().await);
            let _launches = self.launch_gate.lock().await;
            self.tickets.revoke_all()?;
            self.clear_app_credentials(None).await?;
            return Err(crate::SdkError::api_failure(
                3414,
                "host account changed during device session refresh".into(),
            ));
        }
        pending.authenticated();
        tracing::debug!("platform host account credential refreshed");
        Ok(())
    }

    /// Clears local account authority and removes the exiting account's device push tokens.
    ///
    /// The local sign-out takes effect even if the remote endpoint cleanup fails.
    pub async fn on_host_logout(&self) -> SdkResult<()> {
        let _turn = self.bindings.device_gate.lock().await;
        let launches = self.launch_gate.lock().await;
        let device = match self.device_sessions() {
            Ok(provider) => provider.take_session().await,
            Err(_) => None,
        };
        self.bindings.clear_account()?;
        self.set_account_state(AccountState::Unbound);
        self.tickets.revoke_all()?;
        drop(launches);
        let storage_result = self.clear_app_credentials(None).await;
        let Some(device) = device else {
            return storage_result;
        };
        #[cfg(feature = "im")]
        let push_result =
            crate::im::app_runtime::unregister_device_on_host_logout(self, device.clone()).await;
        #[cfg(not(feature = "im"))]
        let push_result = Ok(());
        if self.identity == HostIdentity::Native && device.user_ref().is_some() {
            crate::app_token::logout_native(self, &device).await?;
        }
        storage_result.and(push_result)
    }

    /// Closes this application's binding and optionally clears its local data.
    pub async fn unbind_app(&self, app_id: &str, keep_data: bool) -> SdkResult<()> {
        let namespace = AppNamespace::new(app_id)?;
        let turn = self.bindings.device_gate.clone().lock_owned().await;
        if !self.bindings.remove(&namespace, keep_data)? {
            self.set_account_state(AccountState::Unbound);
        }
        self.tickets.revoke_selector(app_id, None)?;
        self.clear_app_credentials(Some(namespace.app_id())).await?;
        #[cfg(feature = "file")]
        self.open_uploads
            .close_app(self, &namespace, keep_data)
            .await?;

        #[cfg(not(target_arch = "wasm32"))]
        if !keep_data {
            let root = self.storage_root().to_owned();
            return self
                .runtime()
                .spawn_blocking(move || {
                    let _turn = turn;
                    remove_app_files(&root, &namespace)
                })
                .await
                .map_err(|_| storage_cleanup_error())?;
        }
        #[cfg(all(target_arch = "wasm32", feature = "im"))]
        if !keep_data {
            crate::im::app_runtime::clear_browser_outbox(self, &namespace).await?;
        }
        #[cfg(all(target_arch = "wasm32", feature = "store"))]
        if !keep_data {
            crate::app_store::clear_browser_store(self, &namespace).await?;
        }
        #[cfg(all(target_arch = "wasm32", not(any(feature = "im", feature = "store"))))]
        let _ = keep_data;
        drop(turn);
        Ok(())
    }

    /// Clears stored grants even when regular application data will be kept.
    pub(crate) async fn clear_app_credentials(&self, app_id: Option<&str>) -> SdkResult<()> {
        if let Some(vault) = &self.credential_vault {
            vault.clear(self, app_id).await?;
        }
        Ok(())
    }
}

/// A valid launch still needs an account binding before opening its readiness stream.
fn bridge_account_not_bound() -> SdkError {
    crate::SdkError::api_failure(9011, "platform account not bound".into())
}

/// Remove only the canonical application's directory under the configured root.
#[cfg(not(target_arch = "wasm32"))]
fn remove_app_files(root: &std::path::Path, app: &AppNamespace) -> SdkResult<()> {
    use std::io::ErrorKind;
    match std::fs::canonicalize(root) {
        Ok(canonical) if canonical == root => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        _ => return Err(storage_cleanup_error()),
    }
    match std::fs::remove_dir_all(app.file_dir(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(storage_cleanup_error()),
    }
}

/// Report an application cleanup failure without exposing local paths.
#[cfg(not(target_arch = "wasm32"))]
fn storage_cleanup_error() -> SdkError {
    SdkError::StorageError("could not clear the application file directory".into())
}

/// Report unavailable application binding state without identifiers.
fn registry_unavailable() -> SdkError {
    SdkError::Internal("application binding registry unavailable".into())
}

/// Use the platform's initialization code for an invalidated binding.
fn inactive_session() -> SdkError {
    crate::SdkError::api_failure(9010, "application session is no longer bound".into())
}
