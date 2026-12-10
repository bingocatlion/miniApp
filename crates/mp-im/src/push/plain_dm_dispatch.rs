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
use super::offline_outbox::worker::{settle_endpoint, Intent};
use super::plain_dm::{incoming, read_route, retry_event_id};
use super::postgres_endpoints::PostgresDeviceTokenEndpoints;
use super::provider::{CredentialSource, ExternalPushProvider, PushPayload, PushResult};
use super::retry_config::ExternalPushRetryWorkerConfig;
use super::token_envelope::DeviceTokenEnvelopeKeyProvider;
use super::token_targets::{DeviceTokenEndpointPushResolver, ResolvedDeviceTokenEndpoint};
use crate::cluster::SharedClusterRegistry;
use crate::envelope::rpc::PgPool;
use crate::protocol::platform_auth::PlatformSessionAuthenticator;
use crate::updates::types::{PushType, UpdateMessage};
use futures_util::{stream, StreamExt};
use mp_kernel::im_push::DevicePushProvider;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Semaphore};

const MAX_IN_FLIGHT_EVENTS: usize = 16;
const MAX_TARGETS_PER_MESSAGE: usize = 4;
type CredentialRejectionObserver = dyn Fn(DevicePushProvider) + Send + Sync;

/// Result of revalidating a persisted route and, where eligible, contacting the provider.
#[cfg(feature = "gateway-bin")]
pub(crate) enum PlainDmRetryResult {
    Sent,
    Terminal(&'static str),
    Transient(String),
}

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
        }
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

    /// Processes leased intents and keeps already claimed work running during shutdown.
    #[cfg(feature = "gateway-bin")]
    pub async fn run_durable(
        &self,
        hosts: Vec<(uuid::Uuid, i64)>,
        wake: Arc<tokio::sync::Notify>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        use super::offline_outbox::worker::{claim, settle};
        use std::time::Duration;
        use tokio::sync::broadcast::error::TryRecvError;

        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut next_host = 0;
        loop {
            tokio::select! {
                biased;
                _ = shutdown.recv() => return,
                _ = wake.notified() => {},
                _ = tick.tick() => {},
            }
            let mut batch = Vec::with_capacity(MAX_IN_FLIGHT_EVENTS);
            let mut more_may_be_ready = false;
            let mut stopping = false;
            for remaining_hosts in (1..=hosts.len()).rev() {
                if !matches!(shutdown.try_recv(), Err(TryRecvError::Empty)) {
                    stopping = true;
                    break;
                }
                let remaining_capacity = MAX_IN_FLIGHT_EVENTS - batch.len();
                if remaining_capacity == 0 {
                    break;
                }
                let (tenant_id, app_id) = hosts[next_host];
                next_host = (next_host + 1) % hosts.len();
                let limit = remaining_capacity.div_ceil(remaining_hosts);
                match claim(self.pool.clone(), tenant_id, app_id, limit as i64).await {
                    Ok(intents) => {
                        more_may_be_ready |= intents.len() == limit;
                        batch.extend(intents);
                    }
                    Err(error) => {
                        tracing::warn!(app_id, %error, "IM offline intent claim unavailable");
                    }
                }
            }
            stream::iter(batch)
                .for_each_concurrent(MAX_IN_FLIGHT_EVENTS, |intent| async move {
                    let app_id = intent.app_id;
                    let result = tokio::time::timeout(
                        Duration::from_secs(45),
                        self.deliver_position(app_id, intent.user_id, intent.pts, Some(&intent)),
                    )
                    .await
                    .unwrap_or(Err("provider dispatch deadline elapsed"));
                    if let Err(reason) = result {
                        tracing::debug!(
                            app_id,
                            pts = intent.pts,
                            reason,
                            "IM offline intent deferred"
                        );
                    }
                    if let Err(error) = settle(self.pool.clone(), intent, result.is_ok()).await {
                        tracing::warn!(app_id, %error, "IM offline intent settlement unavailable");
                    }
                })
                .await;
            if stopping {
                return;
            }
            if more_may_be_ready {
                wake.notify_one();
            }
        }
    }

    /// Validates that the update describes an incoming canonical message.
    pub async fn deliver(&self, update: &UpdateMessage) -> Result<(), &'static str> {
        if incoming(&update.update, update.user_id, update.pts).is_none() {
            return Ok(());
        }
        self.deliver_position(update.app_id, update.user_id, update.pts, None)
            .await
    }

    /// Re-reads ownership, unread state and presence before handing off a vendor alert.
    async fn deliver_position(
        &self,
        app_id: i64,
        user_id: i64,
        pts: i64,
        intent: Option<&Intent>,
    ) -> Result<(), &'static str> {
        let Some(route) = read_route(self.pool.clone(), app_id, user_id, pts)
            .await
            .map_err(|_| "push route unavailable")?
        else {
            return Ok(());
        };
        if route.device_ids.is_empty() {
            return Ok(());
        }
        let online = self
            .presence
            .online_devices(&self.registry, app_id, user_id)
            .await?;
        let mut candidates = Vec::new();
        for device_id in route
            .device_ids
            .into_iter()
            .filter(|device| !online.contains(device))
        {
            let active = self
                .authority
                .has_active_push_owner(route.tenant_id, app_id, user_id, device_id)
                .await
                .map_err(|_| "push owner lookup unavailable")?;
            if !active {
                continue;
            }
            let owner = DeviceTokenEndpointOwnerScope {
                tenant_id: route.tenant_id,
                app_id,
                owner: DeviceTokenOwnerRelation { user_id, device_id },
            };
            candidates.extend(
                self.targets
                    .list_for_notification(owner, PushDeliveryClass::Visible)
                    .await
                    .map_err(|_| "push endpoints unavailable")?,
            );
        }
        self.send_targets(candidates, &route.payload, app_id, pts, intent)
            .await
    }

    /// Sends to every eligible endpoint, bounded per message and across first attempts.
    async fn send_targets(
        &self,
        candidates: Vec<ResolvedDeviceTokenEndpoint>,
        payload: &PushPayload,
        app_id: i64,
        pts: i64,
        intent: Option<&Intent>,
    ) -> Result<(), &'static str> {
        let mut sends = stream::iter(candidates)
            .map(|endpoint| async move {
                let settlement = intent.map(|intent| {
                    let mut key = format!("{}:{}", endpoint.owner.device_id, endpoint.version);
                    ExternalPushEndpointIdentity::new(endpoint.key.clone(), endpoint.version)
                        .scope_event_id(&mut key);
                    (intent, key)
                });
                if settlement
                    .as_ref()
                    .is_some_and(|(intent, key)| intent.settled_endpoints.contains(key))
                {
                    return Ok(());
                }
                let _permit = self
                    .endpoint_permits
                    .acquire()
                    .await
                    .expect("the dispatcher never closes the endpoint semaphore");
                self.send(&endpoint, payload, pts).await?;
                if let Some((intent, key)) = settlement {
                    let recorded = settle_endpoint(self.pool.clone(), intent, key)
                        .await
                        .map_err(|_| "offline endpoint settlement unavailable")?;
                    if !recorded {
                        return Err("offline intent lease no longer current");
                    }
                }
                Ok(())
            })
            .buffer_unordered(MAX_TARGETS_PER_MESSAGE);
        let mut outcome = Ok(());
        while let Some(result) = sends.next().await {
            if let Err(reason) = result {
                tracing::warn!(app_id, pts, reason, "IM offline push outcome unavailable");
                outcome = Err("one or more push outcomes unavailable");
            }
        }
        outcome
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

    /// Rebuilds the alert from durable state and sends only to the still-current endpoint.
    #[cfg(feature = "gateway-bin")]
    pub(crate) async fn retry(&self, record: &ExternalPushFailureRecord) -> PlainDmRetryResult {
        use super::plain_dm::retry_position;
        use PlainDmRetryResult::{Sent, Terminal, Transient};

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
        let Some(identity) = &record.endpoint_identity else {
            return Terminal("missing_endpoint_identity");
        };
        let app_id = record.app_id;
        let user_id = record.user_id;
        let route = match read_route(self.pool.clone(), app_id, user_id, pts).await {
            Ok(Some(route)) => route,
            Ok(None) => return Terminal("no_unread_im_message"),
            Err(_) => return Transient("im_push_route_unavailable".into()),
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

        match self.send_to_provider(endpoint, &route.payload).await {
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

    /// Reports explicit credential rejection through the same path for delivery and retry.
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct Offline;

    #[async_trait::async_trait]
    impl LocalDevicePresence for Offline {
        /// Supplies an empty local view for the provider-result contract.
        async fn devices(&self, _: i64, _: i64) -> Result<HashSet<i64>, &'static str> {
            Ok(HashSet::new())
        }
    }

    #[derive(Clone, Debug)]
    enum FixtureProvider {
        Immediate(PushResult),
        SlowAndFast(Arc<tokio::sync::Notify>),
        CountAndWait(Arc<AtomicUsize>),
    }

    #[async_trait::async_trait]
    impl ExternalPushProvider for FixtureProvider {
        /// Selects the FCM endpoint type for this test.
        fn name(&self) -> &str {
            "fcm"
        }

        /// Checks that the endpoint was opened inside delivery and that the alert is generic.
        async fn send(&self, token: &str, payload: &PushPayload) -> PushResult {
            assert_eq!(payload.title.as_deref(), Some("New message"));
            assert!(payload.body.is_none());
            assert_eq!(payload.data.len(), 3);
            match self {
                Self::Immediate(result) => {
                    assert_eq!(token, "fixture-offline-token");
                    result.clone()
                }
                Self::SlowAndFast(fast_finished) => match token {
                    "fixture-offline-token" => {
                        fast_finished.notified().await;
                        PushResult::Transient("HTTP 503".into())
                    }
                    "fixture-fast-token" => {
                        fast_finished.notify_one();
                        PushResult::Sent
                    }
                    _ => panic!("unexpected endpoint in provider fixture"),
                },
                Self::CountAndWait(started) => {
                    started.fetch_add(1, Ordering::Relaxed);
                    std::future::pending().await
                }
            }
        }

        /// Makes the provider selectable in its configured host.
        fn is_available(&self) -> bool {
            true
        }
    }

    #[async_trait::async_trait]
    impl CredentialSource for FixtureProvider {
        /// Resolves the scoped provider fixture at its current revision.
        async fn resolve(
            &self,
            tenant_id: Uuid,
            app_id: i64,
            provider: DevicePushProvider,
        ) -> Result<HostPushProvider, CredentialSourceError> {
            assert_eq!(provider, DevicePushProvider::Fcm);
            Ok(HostPushProvider::Configured {
                provider: Arc::new(self.clone()),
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

    /// Provides a scoped vendor and in-memory failure store without contacting the database.
    fn dispatcher_fixture(
        provider: FixtureProvider,
    ) -> (PlainDmPushDispatcher, Arc<InMemoryExternalPushFailureStore>) {
        let pool = Pool::builder()
            .min_idle(Some(0))
            .build_unchecked(ConnectionManager::new("postgresql://127.0.0.1:1/unused"));
        let failures = Arc::new(InMemoryExternalPushFailureStore::new(4));
        let dispatcher = PlainDmPushDispatcher::new(
            pool.clone(),
            Arc::new(UnavailableDeviceTokenEnvelopeKeyProvider),
            Arc::new(provider),
            failures.clone(),
            PlatformSessionAuthenticator::new(pool, &[0x51; 32], chrono::Utc::now),
            Arc::new(ClusterDevicePresence::new(1, Arc::new(Offline), |_| Ok(()))),
            Arc::new(InMemoryClusterRegistry::new(1, "fixture".into(), 1)),
        );
        (dispatcher, failures)
    }

    /// A stuck provider request must not prevent another device from receiving the alert.
    #[tokio::test]
    async fn should_send_to_a_second_endpoint_while_the_first_waits() {
        // given
        let provider = FixtureProvider::SlowAndFast(Arc::new(tokio::sync::Notify::new()));
        let (dispatcher, failures) = dispatcher_fixture(provider);
        let (slow, payload) = alert_fixture();
        let slow_identity = ExternalPushEndpointIdentity::new(slow.key.clone(), slow.version);
        let fast = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            DevicePushProvider::Fcm,
            "fixture-fast-token",
            "fixture-fast-hash",
            5,
        );

        // when
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            dispatcher.send_targets(vec![slow, fast], &payload, 1, 42, None),
        )
        .await
        .expect("the fast endpoint must be contacted while the slow request is in flight")
        .expect("the transient failure must be persisted before settling the intent");

        // then
        let pending = failures.list_due(i64::MAX, 4).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].endpoint_identity, Some(slow_identity));
    }

    /// Counts actual provider calls while all eligible endpoints are held in flight.
    #[tokio::test]
    async fn should_bound_first_push_attempts_per_message_and_across_messages() {
        // given
        let started = Arc::new(AtomicUsize::new(0));
        let (dispatcher, _) = dispatcher_fixture(FixtureProvider::CountAndWait(started.clone()));
        let (_, payload) = alert_fixture();
        let targets = || {
            (0..8)
                .map(|index| {
                    ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
                        DevicePushProvider::Fcm,
                        "fixture-offline-token",
                        &format!("fixture-hash-{index}"),
                        1,
                    )
                })
                .collect()
        };

        // when
        {
            let single = dispatcher.send_targets(targets(), &payload, 1, 42, None);
            tokio::pin!(single);
            assert!(futures_util::poll!(single.as_mut()).is_pending());
            assert_eq!(started.swap(0, Ordering::Relaxed), 4);
        }
        let batch = futures_util::future::join_all(
            (43..48).map(|pts| dispatcher.send_targets(targets(), &payload, 1, pts, None)),
        );
        tokio::pin!(batch);

        // then
        assert!(futures_util::poll!(batch.as_mut()).is_pending());
        assert_eq!(started.load(Ordering::Relaxed), 16);
    }

    /// Uses a protected FCM endpoint and an alert carrying conversation routing metadata.
    fn alert_fixture() -> (ResolvedDeviceTokenEndpoint, PushPayload) {
        let endpoint = ResolvedDeviceTokenEndpoint::test_endpoint_with_identity(
            DevicePushProvider::Fcm,
            "fixture-offline-token",
            "fixture-hash",
            9,
        );
        let payload = PushPayload {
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
        };
        (endpoint, payload)
    }

    /// Verifies the first attempt queues a short-lived vendor failure with opaque version fencing.
    #[tokio::test]
    async fn should_schedule_transient_first_attempt_with_endpoint_identity() {
        let (dispatcher, failures) = dispatcher_fixture(FixtureProvider::Immediate(
            PushResult::Transient("HTTP 503".into()),
        ));
        let dispatcher = dispatcher.with_credential_rejection_observer(|provider| {
            panic!("transient failure counted as credential rejection for {provider:?}")
        });
        let (endpoint, payload) = alert_fixture();
        dispatcher.send(&endpoint, &payload, 42).await.unwrap();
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

    /// Reports the rejecting provider once and leaves the failed attempt out of the retry queue.
    #[tokio::test]
    async fn should_observe_provider_when_credentials_are_rejected() {
        // given
        let (dispatcher, failures) =
            dispatcher_fixture(FixtureProvider::Immediate(PushResult::CredentialRejected));
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dispatcher = dispatcher.with_credential_rejection_observer({
            let observed = Arc::clone(&observed);
            move |provider| observed.lock().unwrap().push(provider)
        });
        let (endpoint, payload) = alert_fixture();

        // when
        dispatcher.send(&endpoint, &payload, 42).await.unwrap();

        // then
        assert_eq!(*observed.lock().unwrap(), [DevicePushProvider::Fcm]);
        assert_eq!(failures.len().unwrap(), 1);
        assert!(failures.list_due(i64::MAX, 4).unwrap().is_empty());
    }
}
