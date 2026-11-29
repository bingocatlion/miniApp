//! Compatibility adapter for host endpoint storage and deferred logout.

use crate::repository::{
    AuthRefreshSessionRepository, DevicePushTokenScope, DeviceTokenEndpoint,
    DeviceTokenEndpointKey, DeviceTokenEndpointOwnerScope, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint, RepositoryError,
};
use crate::services::device_token_envelope::DeviceTokenEnvelopeKeyProvider;
use mp_im::push::token_registration::{self, DeviceTokenLogoutAuthority, DeviceTokenMutations};
use std::collections::BTreeSet;
use std::ops::Deref;

pub use token_registration::{
    resolve_device_push_registration_mode, DevicePushRegistrationError, DevicePushRegistrationMode,
    DevicePushRegistrationRequest, DevicePushUnregistrationRequest, PreparedDevicePushRegistration,
    ServerIssuedDevicePushOwnerScope, ServerVerifiedDevicePushOwners, HARMONY_TOKEN_TYPE,
};

/// Registration failures retain the host repository error contract.
pub type DevicePushRegistrationPersistenceError =
    token_registration::DevicePushRegistrationPersistenceError<RepositoryError>;
/// Unregistration failures retain the host repository error contract.
pub type DevicePushUnregistrationError =
    token_registration::DevicePushUnregistrationError<RepositoryError>;

/// Adapts the host's PostgreSQL or ScyllaDB repository to the shared mutation service.
pub(crate) struct HostEndpointStore<R>(pub R);

#[async_trait::async_trait]
impl<R> DeviceTokenMutations for HostEndpointStore<R>
where
    R: Deref + Send + Sync,
    R::Target: DeviceTokenEndpointRepository,
{
    type Error = RepositoryError;

    /// Registers or updates one physical endpoint.
    async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        self.0.register(request).await
    }

    /// Atomically replaces older endpoint bindings in the authenticated device slot.
    async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        self.0.register_for_device(request).await
    }

    /// Returns the current endpoint for a complete scoped key.
    async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, Self::Error> {
        self.0.find(key).await
    }

    /// Returns the endpoints for exactly one authenticated owner.
    async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, Self::Error> {
        self.0.list_for_owner(scope).await
    }

    /// Removes one owner under the snapshot and version fence.
    async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, Self::Error> {
        self.0
            .unregister(key, caller, owner_snapshot, expected_version)
            .await
    }
}

/// Checks the host refresh-session repository before replaying an old logout.
struct HostLogoutAuthority<'a>(&'a dyn AuthRefreshSessionRepository);

#[async_trait::async_trait]
impl DeviceTokenLogoutAuthority<RepositoryError> for HostLogoutAuthority<'_> {
    /// Keeps an endpoint when the account has signed back in on the same device.
    async fn has_active_device_owner(
        &self,
        scope: &DevicePushTokenScope,
    ) -> Result<bool, RepositoryError> {
        self.0.has_active_device_owner(scope).await
    }
}

/// Compatibility façade for callers that use host repository traits.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeviceTokenRegistrationService(token_registration::DeviceTokenRegistrationService);

impl DeviceTokenRegistrationService {
    /// Constructs the stateless normalization and persistence adapter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Normalize a server-scoped registration before any persistence side effect.
    pub fn prepare(
        &self,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<PreparedDevicePushRegistration, DevicePushRegistrationError> {
        self.0.prepare(scope, request, verified_owners)
    }

    /// Persist a server-scoped endpoint registration using encrypted material.
    pub async fn register<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        self.0
            .register(
                &HostEndpointStore(repository),
                key_provider,
                scope,
                request,
                verified_owners,
            )
            .await
    }

    /// Persists a registration and retires older bindings in the authenticated device slot.
    pub async fn register_for_device<R, K>(
        &self,
        repository: &R,
        key_provider: &K,
        scope: DevicePushTokenScope,
        request: DevicePushRegistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<DeviceTokenEndpoint, DevicePushRegistrationPersistenceError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
        K: DeviceTokenEnvelopeKeyProvider + ?Sized,
    {
        self.0
            .register_for_device(
                &HostEndpointStore(repository),
                key_provider,
                scope,
                request,
                verified_owners,
            )
            .await
    }

    /// Each write is fenced against rotations. A retry lists the remaining relations again.
    pub(crate) async fn unregister_current_device<R>(
        &self,
        repository: &R,
        scope: DevicePushTokenScope,
    ) -> Result<bool, DevicePushUnregistrationError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        self.0
            .unregister_current_device(&HostEndpointStore(repository), scope)
            .await
    }

    /// Replays deferred cleanup only while the logged-out account still has no active device session.
    pub(crate) async fn recover_device_logout(
        &self,
        repository: &dyn DeviceTokenEndpointRepository,
        sessions: &dyn AuthRefreshSessionRepository,
        scope: DevicePushTokenScope,
    ) -> Result<bool, DevicePushUnregistrationError> {
        self.0
            .recover_device_logout(
                &HostEndpointStore(repository),
                &HostLogoutAuthority(sessions),
                scope,
            )
            .await
    }

    /// Remove only the authenticated caller relation from one physical endpoint.
    pub async fn unregister<R>(
        &self,
        repository: &R,
        scope: DevicePushTokenScope,
        request: DevicePushUnregistrationRequest,
        verified_owners: Option<&ServerVerifiedDevicePushOwners>,
    ) -> Result<bool, DevicePushUnregistrationError>
    where
        R: DeviceTokenEndpointRepository + ?Sized,
    {
        self.0
            .unregister(
                &HostEndpointStore(repository),
                scope,
                request,
                verified_owners,
            )
            .await
    }
}

#[cfg(all(test, feature = "diesel-backend"))]
mod native_service_tests {
    use super::*;
    #[cfg(feature = "diesel-backend")]
    use crate::db::DbConnection;
    #[cfg(feature = "diesel-backend")]
    use crate::repository::diesel_impl::DieselDeviceTokenEndpointRepository;
    use crate::repository::{
        DeviceTokenEndpointOutboxKind, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    };
    use crate::services::device_token_envelope::{
        self, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeKeyError,
        DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
    };
    #[cfg(feature = "diesel-backend")]
    use diesel::r2d2::{ConnectionManager, Pool};
    use futures_util::future::join_all;
    use std::collections::BTreeSet;
    #[cfg(feature = "diesel-backend")]
    use std::process::Command;
    use uuid::Uuid;

    const NATIVE_SQL_SERVICE_RESTART_TENANT_ENV: &str =
        "DEVICE_TOKEN_NATIVE_SQL_SERVICE_RESTART_TENANT";

    #[derive(Clone, Copy)]
    pub(super) struct TestKeyProvider;

    impl DeviceTokenEnvelopeKeyProvider for TestKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            Ok((7, [0x11; 32]))
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            (key_version == 7)
                .then_some([0x11; 32])
                .ok_or(DeviceTokenEnvelopeKeyError::Unavailable)
        }
    }

    #[cfg(feature = "diesel-backend")]
    fn repository() -> DieselDeviceTokenEndpointRepository {
        // Lib unit tests hide DATABASE_URL at start (AB-H-26); the native-SQL tests read it through test_support.
        let url = crate::test_support::database_url("device token native SQL service tests");
        let pool = Pool::builder()
            .max_size(4)
            .build(ConnectionManager::<DbConnection>::new(url))
            .expect("native SQL pool");
        #[cfg(feature = "diesel-backend")]
        {
            DieselDeviceTokenEndpointRepository::new(pool)
        }
    }

    fn scope() -> DevicePushTokenScope {
        scope_for(Uuid::new_v4())
    }

    pub(super) fn scope_for(tenant_id: Uuid) -> DevicePushTokenScope {
        DevicePushTokenScope {
            tenant_id,
            app_id: 41,
            user_id: 71,
            device_id: 81,
        }
    }

    pub(super) fn request(expected_version: Option<u64>) -> DevicePushRegistrationRequest {
        DevicePushRegistrationRequest {
            token_type: 9,
            token: "native-sql-apns-voip-token".into(),
            app_sandbox: false,
            secret: b"native-sql-voip-secret".to_vec(),
            no_muted: true,
            other_uids: vec![72],
            expected_version,
        }
    }

    pub(super) fn verified_owners() -> ServerVerifiedDevicePushOwners {
        ServerVerifiedDevicePushOwners::from_authority(vec![72])
            .expect("test owner evidence must be valid")
    }

    pub(super) async fn assert_round_trip<R>(repository: &R)
    where
        R: DeviceTokenEndpointRepository + Sync,
    {
        // given
        let service = DeviceTokenRegistrationService::new();
        let key_provider = TestKeyProvider;
        let scope = scope();
        let verified_owners = verified_owners();

        // when
        let first = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(None),
                Some(&verified_owners),
            )
            .await
            .expect("first native SQL registration");
        let replay = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(Some(first.version)),
                Some(&verified_owners),
            )
            .await
            .expect("idempotent native SQL registration replay");

        // then
        assert_eq!(replay, first);
        let stored = repository
            .find(&first.key)
            .await
            .expect("native SQL endpoint readback")
            .expect("stored native SQL endpoint");
        let context = DeviceTokenEnvelopeContext {
            scope: scope.clone(),
            token_type: stored.key.token_type,
            app_sandbox: stored.key.app_sandbox,
            token_hash: stored.key.token_hash.clone(),
        };
        assert_eq!(
            device_token_envelope::open(
                &key_provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &stored.encrypted_token,
            )
            .expect("native SQL token envelope decrypts"),
            b"native-sql-apns-voip-token"
        );
        assert_eq!(
            device_token_envelope::open(
                &key_provider,
                &context,
                DeviceTokenMaterialKind::Secret,
                stored
                    .encrypted_secret
                    .as_deref()
                    .expect("stored native SQL secret envelope"),
            )
            .expect("native SQL secret envelope decrypts"),
            b"native-sql-voip-secret"
        );
        assert_eq!(
            repository
                .list_outbox(&first.key)
                .await
                .expect("initial native SQL outbox")
                .len(),
            1
        );

        assert!(service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(Some(first.version + 1)),
                Some(&verified_owners),
            )
            .await
            .is_err());
        assert_eq!(
            repository
                .find(&first.key)
                .await
                .expect("read endpoint after stale CAS")
                .expect("endpoint must remain")
                .version,
            first.version
        );

        assert!(service
            .unregister(
                repository,
                scope.clone(),
                DevicePushUnregistrationRequest {
                    token_type: 9,
                    token: "native-sql-apns-voip-token".into(),
                    other_uids: vec![72],
                    expected_version: Some(first.version),
                },
                Some(&verified_owners),
            )
            .await
            .expect("caller-only native SQL unregister"));
        let remaining = repository
            .find(&first.key)
            .await
            .expect("remaining native SQL endpoint")
            .expect("sibling owner retains endpoint");
        assert_eq!(
            remaining.owner_snapshot,
            BTreeSet::from([DeviceTokenOwnerRelation {
                user_id: 72,
                device_id: scope.device_id,
            }])
        );
        let outbox = repository
            .list_outbox(&first.key)
            .await
            .expect("final native SQL outbox");
        assert_eq!(outbox.len(), 2);
        assert_eq!(outbox[1].kind, DeviceTokenEndpointOutboxKind::OwnerRemoved);
        assert_eq!(outbox[1].version, remaining.version);
    }

    pub(super) async fn assert_concurrent_versioned_mutations<R>(repository: &R)
    where
        R: DeviceTokenEndpointRepository + Sync,
    {
        let service = DeviceTokenRegistrationService::new();
        let key_provider = TestKeyProvider;
        let scope = scope();
        let verified_owners = verified_owners();
        let first = service
            .register(
                repository,
                &key_provider,
                scope.clone(),
                request(None),
                Some(&verified_owners),
            )
            .await
            .expect("initial native registration");

        let outcomes = join_all((0..8).map(|index| {
            let scope = scope.clone();
            let verified_owners = verified_owners.clone();
            async move {
                let mut replacement = request(Some(first.version));
                replacement.secret = format!("native-replacement-{index}").into_bytes();
                service
                    .register(
                        repository,
                        &key_provider,
                        scope,
                        replacement,
                        Some(&verified_owners),
                    )
                    .await
            }
        }))
        .await;

        assert_eq!(
            outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
            1,
            "exactly one stale replacement may win"
        );
        let key = outcomes
            .iter()
            .find_map(|outcome| outcome.as_ref().ok().map(|endpoint| endpoint.key.clone()))
            .expect("the winning replacement must return an endpoint");
        let final_endpoint = repository
            .find(&key)
            .await
            .expect("concurrent endpoint readback")
            .expect("concurrent endpoint must remain");
        assert_eq!(final_endpoint.version, first.version + 1);
        assert_eq!(
            repository
                .list_outbox(&key)
                .await
                .expect("concurrent outbox readback")
                .len(),
            2
        );
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_round_trip_device_token_service_through_native_sql() {
        assert_round_trip(&repository()).await;
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_replay_encrypted_registration_after_native_sql_service_process_restart() {
        assert_restart_replay().await;
    }

    #[cfg(feature = "diesel-backend")]
    async fn assert_restart_replay() {
        if let Some(value) = std::env::var_os(NATIVE_SQL_SERVICE_RESTART_TENANT_ENV) {
            let tenant_id = value
                .to_string_lossy()
                .parse::<Uuid>()
                .expect("restart tenant UUID");
            let repository = repository();
            DeviceTokenRegistrationService::new()
                .register(
                    &repository,
                    &TestKeyProvider,
                    scope_for(tenant_id),
                    request(None),
                    Some(&verified_owners()),
                )
                .await
                .expect("seed native SQL service registration before restart");
            return;
        }

        let tenant_id = Uuid::new_v4();
        let status = Command::new(std::env::current_exe().expect("current test executable"))
            .arg(
                "services::device_token_registration::native_service_tests::should_replay_encrypted_registration_after_native_sql_service_process_restart",
            )
            .arg("--exact")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env(
                NATIVE_SQL_SERVICE_RESTART_TENANT_ENV,
                tenant_id.to_string(),
            )
            // This process removed DATABASE_URL at start; the seed process needs it to find the same database.
            .env(
                "DATABASE_URL",
                crate::test_support::database_url("device token native SQL service restart"),
            )
            .status()
            .expect("run native SQL service seed process");
        assert!(status.success(), "native SQL service seed failed: {status}");

        let scope = scope_for(tenant_id);
        let restarted_repository = repository();
        let replay = DeviceTokenRegistrationService::new()
            .register(
                &restarted_repository,
                &TestKeyProvider,
                scope,
                request(Some(1)),
                Some(&verified_owners()),
            )
            .await
            .expect("replay encrypted native SQL service registration after restart");
        assert_eq!(replay.version, 1);
        assert_ne!(replay.encrypted_token, b"native-sql-apns-voip-token");
        assert_ne!(
            replay.encrypted_secret.as_deref(),
            Some(b"native-sql-voip-secret".as_slice())
        );
        assert_eq!(
            restarted_repository
                .list_outbox(&replay.key)
                .await
                .expect("read native SQL service outbox after restart")
                .len(),
            1
        );
    }

    #[cfg(feature = "diesel-backend")]
    #[tokio::test]
    async fn should_serialize_versioned_device_token_service_mutations_through_native_sql() {
        assert_concurrent_versioned_mutations(&repository()).await;
    }
}
