//! Provider delivery of committed canonical private messages.

use super::credential_source::HostScopedPushProvider;
use super::device_presence::ClusterDevicePresence;
use super::endpoint_contract::{
    DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation, EndpointStoreError,
};
use super::external_push_failure_store::{
    ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStore,
};
use super::external_push_policy::PushDeliveryClass;
use super::plain_dm::{incoming, read_route, retry_event_id};
use super::postgres_endpoints::PostgresDeviceTokenEndpoints;
use super::provider::{CredentialSource, ExternalPushProvider, PushPayload, PushResult};
use super::retry_config::ExternalPushRetryWorkerConfig;
use super::token_envelope::DeviceTokenEnvelopeKeyProvider;
use super::token_targets::{DeviceTokenEndpointPushResolver, ResolvedDeviceTokenEndpoint};
#[cfg(feature = "gateway-bin")]
use super::{
    plain_dm::{PlainDmPushResult, PlainDmRoute},
    web_push::delivery::{WebPushDelivery, PROVIDER as WEB_PUSH_PROVIDER},
};
use crate::cluster::SharedClusterRegistry;
use crate::envelope::rpc::PgPool;
use crate::protocol::platform_auth::PlatformSessionAuthenticator;
use crate::updates::types::{PushType, UpdateMessage};
use futures_util::{stream, StreamExt};
use mp_kernel::im_push::DevicePushProvider;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Semaphore};
#[cfg(feature = "gateway-bin")]
use uuid::Uuid;

const MAX_IN_FLIGHT_EVENTS: usize = 16;
type CredentialRejectionObserver = dyn Fn(DevicePushProvider) + Send + Sync;

/// Resolves current host credentials and sends a generic alert to confirmed offline endpoints.
pub struct PlainDmPushDispatcher {
    pool: PgPool,
    targets: DeviceTokenEndpointPushResolver<EndpointStoreError>,
    providers: [HostScopedPushProvider; 3],
    failures: Arc<dyn ExternalPushFailureStore>,
    authority: PlatformSessionAuthenticator,
    presence: Arc<ClusterDevicePresence>,
    registry: SharedClusterRegistry,
    endpoint_permits: Semaphore,
    credential_rejections: Option<Arc<CredentialRejectionObserver>>,
    retry_delay: i64,
    #[cfg(feature = "gateway-bin")]
    browser: Option<WebPushDelivery>,
}

impl PlainDmPushDispatcher {
    /// Connects the independent message path to native storage, presence and vendor credentials.
    pub fn new(
        pool: PgPool,
        envelope_keys: Arc<dyn DeviceTokenEnvelopeKeyProvider>,
        credentials: Arc<dyn CredentialSource>,
        failures: Arc<dyn ExternalPushFailureStore>,
        authority: PlatformSessionAuthenticator,
        presence: Arc<ClusterDevicePresence>,
        registry: SharedClusterRegistry,
    ) -> Self {
        let providers = [
            DevicePushProvider::Fcm,
            DevicePushProvider::Apns,
            DevicePushProvider::Harmony,
        ]
        .map(|kind| HostScopedPushProvider::new(kind, Arc::clone(&credentials), None));
        Self {
            targets: DeviceTokenEndpointPushResolver::new(
                Arc::new(PostgresDeviceTokenEndpoints::new(pool.clone())),
                envelope_keys,
            ),
            pool,
            providers,
            failures,
            authority,
            presence,
            registry,
            endpoint_permits: Semaphore::new(MAX_IN_FLIGHT_EVENTS),
            credential_rejections: None,
            retry_delay: ExternalPushRetryWorkerConfig::from_env()
                .base_backoff_seconds
                .max(1),
            #[cfg(feature = "gateway-bin")]
            browser: None,
        }
    }

    /// Connects the independent gateway's current browser subscription and transport configuration.
    #[cfg(feature = "gateway-bin")]
    pub fn with_browser_push(mut self, browser: Option<WebPushDelivery>) -> Self {
        self.browser = browser;
        self
    }

    /// Limits retry ownership to gateways that can send browser push.
    #[cfg(feature = "gateway-bin")]
    pub(crate) fn browser_push_configured(&self) -> bool {
        self.browser.is_some()
    }

    /// Observes explicit provider credential rejections without exposing endpoint information.
    pub fn with_credential_rejection_observer(
        mut self,
        observer: impl Fn(DevicePushProvider) + Send + Sync + 'static,
    ) -> Self {
        self.credential_rejections = Some(Arc::new(observer));
        self
    }

    /// Processes committed updates with bounded concurrency, independently of Wire2 delivery.
    pub async fn run(&self, pending: mpsc::Receiver<UpdateMessage>) {
        self.run_queue(pending, None).await;
    }

    /// Closes the queue on shutdown and finishes already accepted dispatches.
    pub async fn run_until_shutdown(
        &self,
        pending: mpsc::Receiver<UpdateMessage>,
        shutdown: broadcast::Receiver<()>,
    ) {
        self.run_queue(pending, Some(shutdown)).await;
    }

    /// Shares dispatch concurrency between caller-owned and managed queues.
    async fn run_queue(
        &self,
        pending: mpsc::Receiver<UpdateMessage>,
        shutdown: Option<broadcast::Receiver<()>>,
    ) {
        stream::unfold(
            (pending, shutdown),
            |(mut pending, mut shutdown)| async move {
                let update = match shutdown.as_mut() {
                    Some(stop) => tokio::select! {
                        biased;
                        _ = stop.recv() => {
                            pending.close();
                            shutdown = None;
                            pending.recv().await
                        }
                        update = pending.recv() => update,
                    },
                    None => pending.recv().await,
                };
                update.map(|update| (update, (pending, shutdown)))
            },
        )
        .for_each_concurrent(MAX_IN_FLIGHT_EVENTS, |update| async move {
            if let Err(reason) = self.deliver(&update).await {
                tracing::debug!(
                    app_id = update.app_id,
                    pts = update.pts,
                    reason,
                    "IM offline push deferred"
                );
            }
        })
        .await;
    }

    /// Re-reads ownership, unread state and presence before handing off a vendor alert.
    pub async fn deliver(&self, update: &UpdateMessage) -> Result<(), &'static str> {
        let app_id = update.app_id;
        let user_id = update.user_id;
        let pts = update.pts;
        if incoming(&update.update, user_id, pts).is_none() {
            return Ok(());
        }
        let Some(route) = read_route(self.pool.clone(), app_id, user_id, pts)
            .await
            .map_err(|_| "push route unavailable")?
        else {
            return Ok(());
        };
        #[cfg(feature = "gateway-bin")]
        let send_browser = route.web_push_eligible && self.browser_push_configured();
        #[cfg(not(feature = "gateway-bin"))]
        let send_browser = false;
        if route.device_ids.is_empty() && !send_browser {
            return Ok(());
        }
        let online = self
            .presence
            .online_devices(&self.registry, app_id, user_id)
            .await?;
        #[cfg(feature = "gateway-bin")]
        if let Some(browser) = self.browser.as_ref().filter(|_| send_browser) {
            let (_, result) = tokio::join!(
                self.deliver_native(&route, app_id, user_id, pts, &online),
                self.deliver_browser(browser, &route, app_id, user_id, pts, &online),
            );
            return result;
        }
        self.deliver_native(&route, app_id, user_id, pts, &online)
            .await;
        Ok(())
    }

    /// Preserves native-vendor routing and error handling for eligible offline devices.
    async fn deliver_native(
        &self,
        route: &super::plain_dm::PlainDmRoute,
        app_id: i64,
        user_id: i64,
        pts: i64,
        online: &std::collections::HashSet<i64>,
    ) {
        for device_id in route
            .device_ids
            .iter()
            .copied()
            .filter(|device| !online.contains(device))
        {
            let active = self
                .authority
                .has_active_push_owner(route.tenant_id, app_id, user_id, device_id)
                .await;
            if !matches!(active, Ok(true)) {
                tracing::debug!(
                    app_id,
                    pts,
                    authority_available = active.is_ok(),
                    "IM offline push owner inactive"
                );
                continue;
            }
            let owner = DeviceTokenEndpointOwnerScope {
                tenant_id: route.tenant_id,
                app_id,
                owner: DeviceTokenOwnerRelation { user_id, device_id },
            };
            let Ok(endpoints) = self
                .targets
                .list_for_notification(owner, PushDeliveryClass::Visible)
                .await
            else {
                tracing::warn!(app_id, pts, "IM offline push endpoints unavailable");
                continue;
            };
            for endpoint in endpoints {
                let _permit = self
                    .endpoint_permits
                    .acquire()
                    .await
                    .expect("the dispatcher never closes the endpoint semaphore");
                if let Err(reason) = self.send(&endpoint, &route.payload, pts).await {
                    tracing::warn!(app_id, pts, reason, "IM offline push outcome unavailable");
                }
            }
        }
    }

    /// Sends to authorized offline browser versions and stores retryable results by exact binding.
    #[cfg(feature = "gateway-bin")]
    async fn deliver_browser(
        &self,
        browser: &WebPushDelivery,
        route: &PlainDmRoute,
        app: i64,
        user: i64,
        pts: i64,
        online: &std::collections::HashSet<i64>,
    ) -> Result<(), &'static str> {
        let targets = browser.active(route.tenant_id, app, user).await?;
        for target in targets
            .into_iter()
            .filter(|target| !online.contains(&target.device_id))
        {
            let version = target.subscription_version;
            let device = target.device_id;
            let (reason, detail, retry) =
                match browser.send(route, app, user, device, version).await {
                    PlainDmPushResult::Sent => continue,
                    PlainDmPushResult::Terminal(reason) => (reason, reason.into(), false),
                    PlainDmPushResult::Transient(detail) => ("transient", detail, true),
                };
            let now = chrono::Utc::now().timestamp();
            let store = Arc::clone(&self.failures);
            let delay = self.retry_delay;
            let saved = tokio::task::spawn_blocking(move || {
                let failure = ExternalPushFailureRecord::terminal(
                    app,
                    user,
                    vec![device],
                    Some(device),
                    PushType::PtsUpdate,
                    WEB_PUSH_PROVIDER,
                    detail,
                    now,
                    reason,
                );
                if retry {
                    let retry_key = format!("{}:web:{version}", retry_event_id(pts));
                    store
                        .enqueue_retry(failure.schedule_retry(retry_key, now.saturating_add(delay)))
                } else {
                    store.save_failure(failure)
                }
            })
            .await;
            if !matches!(saved, Ok(Ok(()))) {
                tracing::warn!(app_id = app, pts, "browser push outcome unavailable");
            }
        }
        Ok(())
    }

    /// Dispatches and persists the provider outcome under the endpoint's version.
    async fn send(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
        pts: i64,
    ) -> Result<(), &'static str> {
        let result = self.send_to_provider(endpoint, payload).await;
        let (reason, error) = match result {
            PushResult::Sent => return Ok(()),
            PushResult::InvalidToken => {
                self.targets
                    .remove_invalid(endpoint)
                    .await
                    .map_err(|_| "invalid endpoint changed before cleanup")?;
                return Ok(());
            }
            PushResult::Transient(error) => ("transient", error),
            PushResult::Unavailable(error) => ("provider_unavailable", error),
            PushResult::CredentialRejected => (
                "credential_rejected",
                "upstream credentials rejected".into(),
            ),
        };
        let now = chrono::Utc::now().timestamp();
        let device_id = endpoint.owner.device_id;
        let mut failure = ExternalPushFailureRecord::terminal(
            endpoint.key.app_id,
            endpoint.owner.user_id,
            vec![device_id],
            Some(device_id),
            PushType::PtsUpdate,
            endpoint.provider.as_str(),
            error,
            now,
            reason,
        );
        failure.endpoint_identity = Some(ExternalPushEndpointIdentity::new(
            endpoint.key.clone(),
            endpoint.version,
        ));
        let store = Arc::clone(&self.failures);
        let delay = self.retry_delay;
        tokio::task::spawn_blocking(move || {
            if reason == "transient" {
                store.enqueue_retry(
                    failure.schedule_retry(retry_event_id(pts), now.saturating_add(delay)),
                )
            } else {
                store.save_failure(failure)
            }
        })
        .await
        .map_err(|_| "offline push failure storage task unavailable")?
        .map_err(|_| "offline push failure store unavailable")
    }

    /// Sends through the configured provider and records credential rejections for metrics.
    async fn send_to_provider(
        &self,
        endpoint: &ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        let result = self
            .provider(endpoint.provider)
            .send_endpoint(endpoint, payload)
            .await;
        if let (PushResult::CredentialRejected, Some(observer)) =
            (&result, &self.credential_rejections)
        {
            observer(endpoint.provider);
        }
        result
    }

    /// Rebuilds the alert from durable state and sends only to the still-current endpoint.
    #[cfg(feature = "gateway-bin")]
    pub(crate) async fn retry(&self, record: &ExternalPushFailureRecord) -> PlainDmPushResult {
        use super::plain_dm::retry_position;
        use PlainDmPushResult::{Sent, Terminal, Transient};

        let Some(device_id) = record.device_id.filter(|id| *id > 0) else {
            return Terminal("missing_device_id");
        };
        let Some(pts) = record
            .event_id_or_msg_id
            .as_deref()
            .and_then(retry_position)
            .flatten()
        else {
            return Terminal("invalid_im_retry_position");
        };
        let app_id = record.app_id;
        let user_id = record.user_id;
        let route = match read_route(self.pool.clone(), app_id, user_id, pts).await {
            Ok(Some(route)) => route,
            Ok(None) => return Terminal("no_unread_im_message"),
            Err(_) => return Transient("im_push_route_unavailable".into()),
        };
        if record.provider == WEB_PUSH_PROVIDER {
            return self.retry_browser(record, &route, device_id).await;
        }
        let Some(identity) = &record.endpoint_identity else {
            return Terminal("missing_endpoint_identity");
        };
        let owner = DeviceTokenEndpointOwnerScope {
            tenant_id: route.tenant_id,
            app_id,
            owner: DeviceTokenOwnerRelation { user_id, device_id },
        };
        let endpoints = match self
            .targets
            .list_for_notification(owner, PushDeliveryClass::Visible)
            .await
        {
            Ok(endpoints) => endpoints,
            Err(_) => return Transient("device_endpoints_unavailable".into()),
        };
        let mut provider_endpoints = endpoints
            .iter()
            .filter(|endpoint| endpoint.provider.as_str() == record.provider);
        let mut matching = provider_endpoints.clone();
        let Some(endpoint) =
            matching.find(|endpoint| identity.matches(&endpoint.key, endpoint.version))
        else {
            return if provider_endpoints.next().is_some() {
                Terminal("stale_endpoint_identity")
            } else {
                Terminal("missing_device_token")
            };
        };
        match self
            .presence
            .online_devices(&self.registry, app_id, user_id)
            .await
        {
            Ok(online) if online.contains(&device_id) => return Terminal("device_online"),
            Ok(_) => {}
            Err(_) => return Transient("device_presence_unavailable".into()),
        }
        match self
            .authority
            .has_active_push_owner(route.tenant_id, app_id, user_id, device_id)
            .await
        {
            Ok(true) => {}
            Ok(false) => return Terminal("device_authorization_inactive"),
            Err(_) => return Transient("device_authorization_unavailable".into()),
        }

        match self
            .provider(endpoint.provider)
            .send_endpoint(endpoint, &route.payload)
            .await
        {
            PushResult::Sent => Sent,
            PushResult::Transient(error) => Transient(error),
            PushResult::Unavailable(_) => Terminal("provider_unavailable"),
            PushResult::CredentialRejected => Terminal("credential_rejected"),
            PushResult::InvalidToken => match self.targets.remove_invalid(endpoint).await {
                Ok(_) => Terminal("invalid_device_token"),
                Err(_) => Transient("invalid_endpoint_cleanup_unavailable".into()),
            },
        }
    }

    /// Rechecks online presence and preserves the failed browser subscription version for retries.
    #[cfg(feature = "gateway-bin")]
    async fn retry_browser(
        &self,
        record: &ExternalPushFailureRecord,
        route: &PlainDmRoute,
        device: i64,
    ) -> PlainDmPushResult {
        use PlainDmPushResult::{Terminal, Transient};
        let Some(browser) = &self.browser else {
            return Terminal("browser_push_unconfigured");
        };
        let version = record
            .event_id_or_msg_id
            .as_deref()
            .and_then(|value| value.rsplit_once(":web:"))
            .and_then(|(_, value)| Uuid::parse_str(value).ok())
            .filter(|version| !version.is_nil());
        let Some(version) = version else {
            return Terminal("browser_subscription_version_invalid");
        };
        let (app, user) = (record.app_id, record.user_id);
        match self
            .presence
            .online_devices(&self.registry, app, user)
            .await
        {
            Ok(online) if online.contains(&device) => Terminal("device_online"),
            Ok(_) => browser.send(route, app, user, device, version).await,
            Err(_) => Transient("device_presence_unavailable".into()),
        }
    }

    /// Uses the same configured provider for first and subsequent deliveries.
    fn provider(&self, kind: DevicePushProvider) -> &HostScopedPushProvider {
        match kind {
            DevicePushProvider::Fcm => &self.providers[0],
            DevicePushProvider::Apns => &self.providers[1],
            DevicePushProvider::Harmony => &self.providers[2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::InMemoryClusterRegistry;
    use crate::push::{
        device_presence::LocalDevicePresence,
        external_push_failure_store::InMemoryExternalPushFailureStore,
        provider::{CredentialSourceError, HostPushCredentialScope, HostPushProvider},
        token_envelope::UnavailableDeviceTokenEnvelopeKeyProvider,
    };
    use diesel::r2d2::{ConnectionManager, Pool};
    use std::collections::HashSet;
    use uuid::Uuid;

    struct Offline;

    #[async_trait::async_trait]
    impl LocalDevicePresence for Offline {
        /// Supplies an empty local view for the provider-result contract.
        async fn devices(&self, _: i64, _: i64) -> Result<HashSet<i64>, &'static str> {
            Ok(HashSet::new())
        }
    }

    #[derive(Debug)]
    struct TemporarilyUnavailable;

    #[async_trait::async_trait]
    impl ExternalPushProvider for TemporarilyUnavailable {
        /// Selects the FCM endpoint type for this test.
        fn name(&self) -> &str {
            "fcm"
        }

        /// Checks that the endpoint was opened inside delivery and that the alert is generic.
        async fn send(&self, token: &str, payload: &PushPayload) -> PushResult {
            assert_eq!(token, "fixture-offline-token");
            assert_eq!(payload.title.as_deref(), Some("New message"));
            assert!(payload.body.is_none());
            assert_eq!(payload.data.len(), 3);
            PushResult::Transient("HTTP 503".into())
        }

        /// Makes the provider selectable in its configured host.
        fn is_available(&self) -> bool {
            true
        }
    }

    #[async_trait::async_trait]
    impl CredentialSource for TemporarilyUnavailable {
        /// Resolves the scoped provider fixture at its current revision.
        async fn resolve(
            &self,
            tenant_id: Uuid,
            app_id: i64,
            provider: DevicePushProvider,
        ) -> Result<HostPushProvider, CredentialSourceError> {
            assert_eq!(provider, DevicePushProvider::Fcm);
            Ok(HostPushProvider::Configured {
                provider: Arc::new(Self),
                credential: HostPushCredentialScope {
                    tenant_id,
                    app_id,
                    host_app_id: Uuid::new_v4(),
                    provider,
                    revision: 3,
                },
            })
        }
    }

    /// Verifies the first attempt queues a short-lived vendor failure with opaque version fencing.
    #[tokio::test]
    async fn should_schedule_transient_first_attempt_with_endpoint_identity() {
        let pool = Pool::builder()
            .min_idle(Some(0))
            .build_unchecked(ConnectionManager::new("postgresql://127.0.0.1:1/unused"));
        let failures = Arc::new(InMemoryExternalPushFailureStore::new(4));
        let dispatcher = PlainDmPushDispatcher::new(
            pool.clone(),
            Arc::new(UnavailableDeviceTokenEnvelopeKeyProvider),
            Arc::new(TemporarilyUnavailable),
            failures.clone(),
            PlatformSessionAuthenticator::new(pool, &[0x51; 32], chrono::Utc::now),
            Arc::new(ClusterDevicePresence::new(1, Arc::new(Offline), |_| Ok(()))),
            Arc::new(InMemoryClusterRegistry::new(1, "fixture".into(), 1)),
        );
        let endpoint = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            DevicePushProvider::Fcm,
            "fixture-offline-token",
            "fixture-hash",
            9,
        );
        dispatcher
            .send(
                &endpoint,
                &PushPayload {
                    title: None,
                    body: Some("private text".into()),
                    data: [
                        ("session_ref".into(), "conv_fixture".into()),
                        ("unread".into(), "2".into()),
                        ("sender_id".into(), "17".into()),
                    ]
                    .into(),
                    badge: Some(2),
                    sound: Some("default".into()),
                },
                42,
            )
            .await
            .unwrap();
        let mut pending = failures.list_due(i64::MAX, 4).unwrap();
        assert_eq!(pending.len(), 1);
        let row = pending.pop().unwrap();
        assert_eq!(
            row.endpoint_identity,
            Some(ExternalPushEndpointIdentity::new(endpoint.key, 9))
        );
        assert!(row.event_id_or_msg_id.unwrap().starts_with("v2-dm:pts:42:"));
        assert_eq!(row.provider_error, "HTTP 503");
        assert!(row.next_retry_at.unwrap() > row.first_failed_at);
    }
}
