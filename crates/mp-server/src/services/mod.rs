//! 业务服务模块
//!
//! IM / 推送 / 授权策略服务只在 feature `im` 下编译（backend-copy-plan §2.3）。

pub mod casbin;
pub mod casbin_adapter;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub mod casbin_reload;
#[cfg(feature = "im")]
pub mod device_token_endpoint_outbox_dispatcher;
#[cfg(feature = "im")]
pub mod device_token_envelope;
#[cfg(feature = "im")]
pub mod device_token_key_retirement;
#[cfg(feature = "im")]
pub mod device_token_registration;
#[cfg(feature = "im")]
pub mod message_auth;

// AccountSecurityService only manages IM authorization policies (used by messaging).
#[cfg(feature = "im")]
pub mod account_security;
pub mod auth;
// Delivers session outbox events to IM updates (UpdatesManager); without `im` the outbox rows are only written.
#[cfg(feature = "im")]
pub mod auth_session_outbox_dispatcher;
#[cfg(feature = "im")]
pub mod authorization_policy_cache;
#[cfg(feature = "im")]
pub mod authorization_policy_event_outbox_dispatcher;
#[cfg(feature = "im")]
pub mod authorization_policy_expiry_dispatcher;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub(crate) mod credential_hint_cache;
#[cfg(feature = "diesel-backend")]
pub mod device_certificate;
#[cfg(feature = "diesel-backend")]
pub mod device_revocation;
#[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
pub mod dimina_version;
#[cfg(feature = "miniapp-distribution")]
pub(crate) mod dist_events;
pub mod file;
#[cfg(feature = "diesel-backend")]
pub mod file_quota;
#[cfg(feature = "diesel-backend")]
pub mod host_app;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub(crate) mod host_key_cache;
#[cfg(all(feature = "im", feature = "diesel-backend"))]
pub mod im_credentials;
#[cfg(feature = "miniapp-distribution")]
pub mod launch_check;
#[cfg(feature = "miniapp-distribution")]
pub mod manifest_release;
pub mod menu;
#[cfg(feature = "im")]
pub mod message;
#[cfg(feature = "im")]
pub mod moderation_report_outbox_dispatcher;
#[cfg(feature = "miniapp-sdk-oauth")]
pub mod open_file_upload;
#[cfg(all(feature = "scylla-backend", feature = "im"))]
pub mod scylla_authorization_policy_repair_dispatcher;
#[cfg(feature = "miniapp-distribution")]
pub mod snapshot_reader;
pub mod tenant;
#[cfg(feature = "diesel-backend")]
pub mod tenant_key;
#[cfg(feature = "diesel-backend")]
pub mod terminal_user;
#[cfg(feature = "diesel-backend")]
pub mod upload_session;
pub mod user;

pub use auth::AuthService;
#[cfg(feature = "im")]
pub use auth_session_outbox_dispatcher::AuthSessionOutboxDispatcher;
#[cfg(feature = "im")]
pub use authorization_policy_event_outbox_dispatcher::{
    AuthorizationPolicyEventOutboxDispatcher, AuthorizationPolicyEventPublisher,
};
#[cfg(feature = "im")]
pub use authorization_policy_expiry_dispatcher::AuthorizationPolicyExpiryDispatcher;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
pub use credential_hint_cache::CredentialCacheInvalidator;
#[cfg(feature = "im")]
pub use device_token_endpoint_outbox_dispatcher::{
    DeviceTokenEndpointInvalidation, DeviceTokenEndpointInvalidationEnvelope,
    DeviceTokenEndpointInvalidationPublisher, DeviceTokenEndpointOutboxDispatcher,
};
#[cfg(all(feature = "mq-nats", feature = "im"))]
pub use device_token_endpoint_outbox_dispatcher::{
    MqDeviceTokenEndpointInvalidationPublisher, DEVICE_TOKEN_ENDPOINT_INVALIDATION_MQ_TOPIC,
};
#[cfg(feature = "im")]
pub use device_token_envelope::UnavailableDeviceTokenEnvelopeKeyProvider;
pub use file::FileService;
pub use menu::MenuService;
#[allow(unused_imports)]
#[cfg(feature = "im")]
pub use message::MessageService;
#[cfg(feature = "im")]
pub use moderation_report_outbox_dispatcher::ModerationReportOutboxDispatcher;
#[cfg(all(feature = "scylla-backend", feature = "im"))]
pub use scylla_authorization_policy_repair_dispatcher::ScyllaAuthorizationPolicyRepairDispatcher;
pub use tenant::TenantService;
pub use user::UserService;

#[allow(unused_imports)]
pub use casbin::CasbinService;
#[allow(unused_imports)]
pub use casbin_adapter::DatabaseAdapter;

#[cfg(all(test, feature = "im"))]
mod device_token_registration_tests {
    use super::device_token_registration::{
        resolve_device_push_registration_mode, DevicePushRegistrationError,
        DevicePushRegistrationMode, DevicePushRegistrationRequest, DevicePushUnregistrationRequest,
        DeviceTokenRegistrationService, ServerIssuedDevicePushOwnerScope,
        ServerVerifiedDevicePushOwners,
    };
    use crate::repository::{
        DevicePushProvider, DevicePushTokenScope, DeviceTokenEndpoint, DeviceTokenEndpointKey,
        DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
        RegisterDeviceTokenEndpoint, RepositoryError,
    };
    use crate::services::device_token_envelope::{
        self, DeviceTokenEnvelopeContext, DeviceTokenEnvelopeKeyError,
        DeviceTokenEnvelopeKeyProvider, DeviceTokenMaterialKind,
    };
    use async_trait::async_trait;
    use chrono::Utc;
    use im_protocol::rpc_context::RpcContext;
    use std::collections::BTreeSet;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };
    use uuid::Uuid;

    type RecordedUnregisterRequest = (
        DeviceTokenEndpointKey,
        DeviceTokenOwnerRelation,
        BTreeSet<DeviceTokenOwnerRelation>,
        Option<u64>,
    );

    #[derive(Default)]
    struct RecordingEndpointRepository {
        request: Mutex<Option<RegisterDeviceTokenEndpoint>>,
        endpoint: Mutex<Option<DeviceTokenEndpoint>>,
        unregister_request: Mutex<Option<RecordedUnregisterRequest>>,
        owner_lookup_calls: AtomicUsize,
    }

    #[async_trait]
    impl DeviceTokenEndpointRepository for RecordingEndpointRepository {
        async fn register(
            &self,
            request: RegisterDeviceTokenEndpoint,
        ) -> Result<DeviceTokenEndpoint, RepositoryError> {
            request.validate().map_err(RepositoryError::Validation)?;
            *self.request.lock().expect("recording repository lock") = Some(request.clone());
            Ok(DeviceTokenEndpoint {
                key: request.key,
                encrypted_token: request.encrypted_token,
                token_key_version: request.token_key_version,
                encrypted_secret: request.encrypted_secret,
                secret_key_version: request.secret_key_version,
                no_muted: request.no_muted,
                owner_snapshot: request.owner_snapshot,
                version: 1,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })
        }

        async fn unregister(
            &self,
            key: &DeviceTokenEndpointKey,
            caller: DeviceTokenOwnerRelation,
            owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
            expected_version: Option<u64>,
        ) -> Result<bool, RepositoryError> {
            *self
                .unregister_request
                .lock()
                .expect("recording repository lock") =
                Some((key.clone(), caller, owner_snapshot, expected_version));
            Ok(true)
        }

        async fn find(
            &self,
            key: &DeviceTokenEndpointKey,
        ) -> Result<Option<DeviceTokenEndpoint>, RepositoryError> {
            Ok(self
                .endpoint
                .lock()
                .expect("recording repository lock")
                .as_ref()
                .filter(|endpoint| endpoint.key == *key)
                .cloned())
        }

        async fn list_outbox(
            &self,
            _key: &DeviceTokenEndpointKey,
        ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, RepositoryError> {
            Err(RepositoryError::Configuration("unused in test".into()))
        }

        async fn list_for_owner(
            &self,
            _scope: &crate::repository::DeviceTokenEndpointOwnerScope,
        ) -> Result<Vec<DeviceTokenEndpoint>, RepositoryError> {
            self.owner_lookup_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .endpoint
                .lock()
                .expect("recording repository lock")
                .clone()
                .into_iter()
                .collect())
        }
    }

    struct TestKeyProvider;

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

    struct IndependentVersionKeyProvider {
        current_key_calls: AtomicUsize,
    }

    impl IndependentVersionKeyProvider {
        fn new() -> Self {
            Self {
                current_key_calls: AtomicUsize::new(0),
            }
        }
    }

    impl DeviceTokenEnvelopeKeyProvider for IndependentVersionKeyProvider {
        fn current_key(&self) -> Result<(u32, [u8; 32]), DeviceTokenEnvelopeKeyError> {
            match self.current_key_calls.fetch_add(1, Ordering::SeqCst) {
                0 => Ok((7, [0x11; 32])),
                _ => Ok((8, [0x22; 32])),
            }
        }

        fn resolve_key(&self, key_version: u32) -> Result<[u8; 32], DeviceTokenEnvelopeKeyError> {
            match key_version {
                7 => Ok([0x11; 32]),
                8 => Ok([0x22; 32]),
                _ => Err(DeviceTokenEnvelopeKeyError::Unavailable),
            }
        }
    }

    fn verified_owners(user_ids: &[i64]) -> ServerVerifiedDevicePushOwners {
        ServerVerifiedDevicePushOwners::from_authority(user_ids.to_vec())
            .expect("test owner evidence must be valid")
    }

    #[test]
    fn should_bind_server_issued_owner_scope_only_to_matching_authenticated_context() {
        // given
        let tenant_id = Uuid::new_v4();
        let owner_scope =
            ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 11, 22, 33, vec![44])
                .expect("server-issued owner scope");
        let context = RpcContext::builder()
            .connection_id("device-token-owner".to_string())
            .session_id(7)
            .device_id(33)
            .user_id(Some(22))
            .app_id(Some(11))
            .auth_session_id(Some("auth-session".to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(2)
            .build();

        // when
        let verified =
            ServerVerifiedDevicePushOwners::from_authenticated_context(&context, &owner_scope)
                .expect("matching authenticated context should bind");

        // then
        assert_eq!(verified.user_ids(), &[44]);
    }

    #[test]
    fn should_reject_server_issued_owner_scope_when_context_app_is_different() {
        // given
        let tenant_id = Uuid::new_v4();
        let owner_scope =
            ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 11, 22, 33, vec![44])
                .expect("server-issued owner scope");
        let context = RpcContext::builder()
            .connection_id("device-token-owner".to_string())
            .session_id(7)
            .device_id(33)
            .user_id(Some(22))
            .app_id(Some(12))
            .auth_session_id(Some("auth-session".to_string()))
            .tenant_id(Some(tenant_id.to_string()))
            .request_id(1)
            .method_id(2)
            .build();

        // when
        let error =
            ServerVerifiedDevicePushOwners::from_authenticated_context(&context, &owner_scope)
                .expect_err("different app scope must be rejected");

        // then
        assert_eq!(
            error,
            DevicePushRegistrationError::InvalidScope(
                "owner scope app_id does not match authenticated context".into()
            )
        );
    }

    #[test]
    fn should_reject_server_issued_owner_scope_when_sibling_list_contains_caller() {
        // given
        let tenant_id = Uuid::new_v4();

        // when
        let error =
            ServerIssuedDevicePushOwnerScope::from_server(tenant_id, 11, 22, 33, vec![22, 44])
                .expect_err("caller must not be repeated as a sibling owner");

        // then
        assert_eq!(error, DevicePushRegistrationError::InvalidOtherUid(22));
    }

    #[test]
    fn should_prepare_registration_with_scope_and_stable_token_hash() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: true,
            other_uids: vec![44, 55],
            expected_version: None,
        };

        let prepared = service
            .prepare(scope.clone(), request, Some(&verified_owners(&[44, 55])))
            .expect("registration should be normalized");

        assert_eq!(prepared.scope, scope);
        assert_eq!(prepared.mode.provider, DevicePushProvider::Fcm);
        assert_eq!(
            prepared.token_hash,
            "f0bba75fabb9b2f6b5046edb4ccf796453b41f66892f8d03f40be27e99f90ce4"
        );
        assert_eq!(prepared.other_uids, vec![44, 55]);
    }

    #[tokio::test]
    async fn should_persist_encrypted_endpoint_and_server_verified_owner_snapshot() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let repository = RecordingEndpointRepository::default();
        let key_provider = TestKeyProvider;
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 9,
            token: "apns-voip-token".to_string(),
            app_sandbox: false,
            secret: b"voip-secret".to_vec(),
            no_muted: true,
            other_uids: vec![44],
            expected_version: None,
        };
        let verified_owners = verified_owners(&[44]);

        // when
        let endpoint = service
            .register(
                &repository,
                &key_provider,
                scope.clone(),
                request,
                Some(&verified_owners),
            )
            .await
            .expect("endpoint registration should persist");

        // then
        assert!(endpoint.encrypted_token.len() > "apns-voip-token".len());
        assert!(endpoint.encrypted_secret.is_some());
        assert!(endpoint.no_muted);
        assert_eq!(endpoint.owner_snapshot.len(), 2);
        let context = DeviceTokenEnvelopeContext {
            scope,
            token_type: endpoint.key.token_type,
            app_sandbox: endpoint.key.app_sandbox,
            token_hash: endpoint.key.token_hash.clone(),
        };
        assert_eq!(
            device_token_envelope::open(
                &key_provider,
                &context,
                DeviceTokenMaterialKind::Token,
                &endpoint.encrypted_token,
            )
            .expect("token envelope should decrypt"),
            b"apns-voip-token"
        );
        assert_eq!(
            repository
                .request
                .lock()
                .expect("recording repository lock")
                .as_ref()
                .expect("registration request recorded")
                .owner_snapshot,
            endpoint.owner_snapshot
        );
    }

    #[tokio::test]
    async fn should_persist_independent_token_and_secret_key_versions() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let repository = RecordingEndpointRepository::default();
        let key_provider = IndependentVersionKeyProvider::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 9,
            token: "apns-voip-token".to_string(),
            app_sandbox: false,
            secret: b"voip-secret".to_vec(),
            no_muted: true,
            other_uids: Vec::new(),
            expected_version: None,
        };

        // when
        service
            .register(
                &repository,
                &key_provider,
                scope,
                request,
                Some(&verified_owners(&[])),
            )
            .await
            .expect("registration should persist independently versioned material");

        // then
        let persisted = repository
            .request
            .lock()
            .expect("recording repository lock")
            .clone()
            .expect("registration request recorded");
        assert_eq!(persisted.token_key_version, 7);
        assert_eq!(persisted.secret_key_version, Some(8));
    }

    #[tokio::test]
    async fn should_forward_client_expected_version_when_registering_device_endpoint() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let repository = RecordingEndpointRepository::default();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: Vec::new(),
            expected_version: Some(7),
        };

        // when
        service
            .register(
                &repository,
                &TestKeyProvider,
                scope,
                request,
                Some(&verified_owners(&[])),
            )
            .await
            .expect("registration should reach the endpoint repository");

        // then
        assert_eq!(
            repository
                .request
                .lock()
                .expect("recording repository lock")
                .as_ref()
                .expect("registration request recorded")
                .expected_version,
            Some(7)
        );
    }

    #[tokio::test]
    async fn should_reject_existing_endpoint_update_without_expected_version_before_persistence() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let caller = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".into(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: Vec::new(),
            expected_version: None,
        };
        let prepared = service
            .prepare(scope.clone(), request.clone(), Some(&verified_owners(&[])))
            .expect("request must be valid before checking endpoint version");
        let repository = RecordingEndpointRepository {
            endpoint: Mutex::new(Some(DeviceTokenEndpoint {
                key: DeviceTokenEndpointKey {
                    tenant_id: scope.tenant_id,
                    app_id: scope.app_id,
                    token_type: request.token_type,
                    app_sandbox: request.app_sandbox,
                    token_hash: prepared.token_hash,
                },
                encrypted_token: vec![1],
                token_key_version: 7,
                encrypted_secret: None,
                secret_key_version: None,
                no_muted: true,
                owner_snapshot: BTreeSet::from([caller]),
                version: 7,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })),
            ..Default::default()
        };

        // when
        let error = service
            .register(
                &repository,
                &TestKeyProvider,
                scope,
                request,
                Some(&verified_owners(&[])),
            )
            .await
            .expect_err("an existing endpoint update requires an expected version");

        // then
        assert!(matches!(
            error,
            super::device_token_registration::DevicePushRegistrationPersistenceError::Validation(
                DevicePushRegistrationError::ExpectedVersionRequired
            )
        ));
        assert!(repository
            .request
            .lock()
            .expect("recording repository lock")
            .is_none());
    }

    #[tokio::test]
    async fn should_forward_stale_client_expected_version_when_unregistering_device_endpoint() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let caller = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let sibling = DeviceTokenOwnerRelation {
            user_id: 44,
            device_id: scope.device_id,
        };
        let key = DeviceTokenEndpointKey {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            token_type: 1,
            app_sandbox: false,
            token_hash: "73fff793651a92729a8553521d5f1c55c9cb417046f1dc0f82b22fc4930b82b3".into(),
        };
        let repository = RecordingEndpointRepository {
            endpoint: Mutex::new(Some(DeviceTokenEndpoint {
                key: key.clone(),
                encrypted_token: vec![1],
                token_key_version: 7,
                encrypted_secret: None,
                secret_key_version: None,
                no_muted: false,
                owner_snapshot: BTreeSet::from([caller, sibling]),
                version: 7,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })),
            ..Default::default()
        };
        let request = DevicePushUnregistrationRequest {
            token_type: 1,
            token: "device-token".into(),
            other_uids: vec![44],
            expected_version: Some(6),
        };

        // when
        let removed = service
            .unregister(&repository, scope, request, Some(&verified_owners(&[44])))
            .await
            .expect("unregister should use the persisted endpoint fence");

        // then
        assert!(removed);
        assert_eq!(
            repository
                .unregister_request
                .lock()
                .expect("recording repository lock")
                .clone(),
            Some((key, caller, BTreeSet::from([caller, sibling]), Some(6)))
        );
    }

    #[tokio::test]
    async fn should_reject_existing_endpoint_removal_without_expected_version_before_persistence() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let caller = DeviceTokenOwnerRelation {
            user_id: scope.user_id,
            device_id: scope.device_id,
        };
        let key = DeviceTokenEndpointKey {
            tenant_id: scope.tenant_id,
            app_id: scope.app_id,
            token_type: 1,
            app_sandbox: false,
            token_hash: "73fff793651a92729a8553521d5f1c55c9cb417046f1dc0f82b22fc4930b82b3".into(),
        };
        let repository = RecordingEndpointRepository {
            endpoint: Mutex::new(Some(DeviceTokenEndpoint {
                key,
                encrypted_token: vec![1],
                token_key_version: 7,
                encrypted_secret: None,
                secret_key_version: None,
                no_muted: false,
                owner_snapshot: BTreeSet::from([caller]),
                version: 7,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            })),
            ..Default::default()
        };
        let request = DevicePushUnregistrationRequest {
            token_type: 1,
            token: "device-token".into(),
            other_uids: Vec::new(),
            expected_version: None,
        };

        // when
        let error = service
            .unregister(&repository, scope, request, Some(&verified_owners(&[])))
            .await
            .expect_err("an existing endpoint removal requires an expected version");

        // then
        assert!(matches!(
            error,
            super::device_token_registration::DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::ExpectedVersionRequired
            )
        ));
        assert!(repository
            .unregister_request
            .lock()
            .expect("recording repository lock")
            .is_none());
    }

    #[tokio::test]
    async fn should_reject_unsupported_token_type_before_unregistration_owner_lookup() {
        // given
        let service = DeviceTokenRegistrationService::new();
        let repository = RecordingEndpointRepository::default();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushUnregistrationRequest {
            token_type: 3,
            token: "unsupported-provider-token".into(),
            other_uids: Vec::new(),
            expected_version: None,
        };

        // when
        let error = service
            .unregister(&repository, scope, request, Some(&verified_owners(&[])))
            .await
            .expect_err("unsupported token types must be rejected before owner lookup");

        // then
        assert!(matches!(
            error,
            super::device_token_registration::DevicePushUnregistrationError::Validation(
                DevicePushRegistrationError::UnsupportedTokenType(3)
            )
        ));
        assert_eq!(repository.owner_lookup_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn should_reject_secret_registration_when_backend_key_is_unavailable() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: b"plaintext-secret-input".to_vec(),
            no_muted: false,
            other_uids: Vec::new(),
            expected_version: None,
        };

        let error = service
            .prepare(scope, request, Some(&verified_owners(&[])))
            .expect_err("secret registration must fail closed without a backend key");

        assert_eq!(error, DevicePushRegistrationError::SecretKeyUnavailable);
    }

    #[test]
    fn should_reject_empty_device_token_before_hashing() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "  ".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: Vec::new(),
            expected_version: None,
        };

        let error = service
            .prepare(scope, request, Some(&verified_owners(&[])))
            .expect_err("empty token must be rejected");

        assert_eq!(error, DevicePushRegistrationError::EmptyToken);
    }

    #[test]
    fn should_reject_non_positive_other_uid_before_persistence() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: vec![44, 0],
            expected_version: None,
        };

        let error = service
            .prepare(scope, request, Some(&verified_owners(&[44])))
            .expect_err("non-positive owner ids must be rejected");

        assert_eq!(error, DevicePushRegistrationError::InvalidOtherUid(0));
    }

    #[test]
    fn should_resolve_fcm_without_sandbox_when_registering_device() {
        // given
        let token_type = 2;
        let app_sandbox = false;
        let secret = b"notification-secret";

        // when
        let mode = resolve_device_push_registration_mode(token_type, app_sandbox, secret, false)
            .expect("FCM registration mode");

        // then
        assert_eq!(
            mode,
            DevicePushRegistrationMode {
                provider: DevicePushProvider::Fcm,
                app_sandbox: false,
                no_muted: false,
                accepts_secret: true,
                apns_voip: false,
            }
        );
    }

    #[test]
    fn should_resolve_apns_normal_without_secret_when_registering_device() {
        // given
        let token_type = 1;
        let app_sandbox = true;

        // when
        let mode = resolve_device_push_registration_mode(token_type, app_sandbox, b"", true)
            .expect("APNS registration mode");

        // then
        assert_eq!(
            mode,
            DevicePushRegistrationMode {
                provider: DevicePushProvider::Apns,
                app_sandbox: true,
                no_muted: true,
                accepts_secret: false,
                apns_voip: false,
            }
        );
    }

    #[test]
    fn should_resolve_apns_voip_with_secret_when_registering_device() {
        // given
        let token_type = 9;
        let app_sandbox = false;
        let secret = b"voip-secret";

        // when
        let mode = resolve_device_push_registration_mode(token_type, app_sandbox, secret, false)
            .expect("APNS VoIP registration mode");

        // then
        assert_eq!(
            mode,
            DevicePushRegistrationMode {
                provider: DevicePushProvider::Apns,
                app_sandbox: false,
                no_muted: false,
                accepts_secret: true,
                apns_voip: true,
            }
        );
    }

    #[test]
    fn should_reject_fcm_sandbox_when_registering_device() {
        // given
        let token_type = 2;

        // when
        let error = resolve_device_push_registration_mode(token_type, true, b"", false)
            .expect_err("FCM sandbox must be rejected");

        // then
        assert_eq!(error, DevicePushRegistrationError::InvalidFcmSandbox);
    }

    #[test]
    fn should_reject_secret_for_apns_normal_when_registering_device() {
        // given
        let token_type = 1;
        let secret = b"not-allowed-for-apns";

        // when
        let error = resolve_device_push_registration_mode(token_type, false, secret, false)
            .expect_err("APNS normal secret must be rejected");

        // then
        assert_eq!(error, DevicePushRegistrationError::InvalidSecretForApns);
    }

    #[test]
    fn should_reject_unsupported_token_type_when_registering_device() {
        // given
        let token_type = 3;

        // when
        let error = resolve_device_push_registration_mode(token_type, false, b"", false)
            .expect_err("unsupported token type must be rejected");

        // then
        assert_eq!(error, DevicePushRegistrationError::UnsupportedTokenType(3));
    }

    #[test]
    fn should_reject_registration_without_server_verified_same_device_owners() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: vec![44],
            expected_version: None,
        };

        let error = service
            .prepare(scope, request, None)
            .expect_err("owner proof is required before registration");

        assert_eq!(error, DevicePushRegistrationError::MissingSameDeviceProof);
    }

    #[test]
    fn should_reject_registration_when_owner_proof_does_not_match_snapshot() {
        let service = DeviceTokenRegistrationService::new();
        let scope = DevicePushTokenScope {
            tenant_id: Uuid::new_v4(),
            app_id: 11,
            user_id: 22,
            device_id: 33,
        };
        let request = DevicePushRegistrationRequest {
            token_type: 2,
            token: "fcm-token".to_string(),
            app_sandbox: false,
            secret: Vec::new(),
            no_muted: false,
            other_uids: vec![44],
            expected_version: None,
        };

        let error = service
            .prepare(scope, request, Some(&verified_owners(&[55])))
            .expect_err("proof must match the complete owner snapshot");

        assert_eq!(error, DevicePushRegistrationError::OwnerProofMismatch);
    }
}
